//! The shares of another computer in the folder explorer. Xiu speaks no protocol for them: a share is reached as the
//! system reaches it, by its own paths on Windows and by what is mounted already on Linux, and who somebody is there
//! is the system's matter alone. Every call runs on a thread of its own, so a computer that does not answer holds
//! nothing up: after a moment the call is given up, and says so.
use super::local::{Local, Map};
use super::source::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;
use xiu_core::session_url::is_share_step;

/// So long a share may take for one step.
pub(crate) const PATIENCE: Duration = Duration::from_secs(8);

/// What the page says where the system has no way to a share.
pub(crate) const MISSING: &str = "This share is not connected on this computer, and Xiu does not connect by itself. \
    Connect it in the file manager of your desktop, or mount it, and look again.";

/// The call was given up. The connection may still be there, so asking again can work.
pub(crate) fn silent() -> Fault {
    Fault::new(Why::Lost, "The other computer does not answer.")
}

type Work = Box<dyn FnOnce(&mut dyn Source) + Send>;

/// A place that is asked on a thread of its own. A call that takes longer than `patience` is given up; until it
/// has come back all the same, every other call is given up at once.
pub(crate) struct Apart {
    ask: Sender<Work>,
    busy: Arc<AtomicBool>,
    patience: Duration,
}

impl Apart {
    pub(crate) fn new(mut inner: Box<dyn Source>, patience: Duration) -> Self {
        let (ask, asked) = channel::<Work>();
        let thread = std::thread::Builder::new().name("share".into());
        // It ends when nobody asks any more. Without a thread every call says that the connection has ended.
        let begun = thread.spawn(move || {
            for work in asked {
                work(&mut *inner);
            }
        });
        if begun.is_err() {
            log::warn!("no thread for a share");
        }
        Self {
            ask,
            busy: Arc::default(),
            patience,
        }
    }

    /// The place is taken until what comes back is dropped: when the work has ended, or was never begun.
    fn take(&self) -> Option<Free> {
        let taken = self.busy.swap(true, Ordering::SeqCst);
        (!taken).then(|| Free(self.busy.clone()))
    }

    fn soon<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut dyn Source) -> Done<T> + Send + 'static,
    ) -> Done<T> {
        let Some(free) = self.take() else {
            return Err(silent());
        };
        let (tell, told) = channel();
        let sent = self.ask.send(Box::new(move |source| {
            let done = work(source);
            drop(free);
            let _ = tell.send(done);
        }));
        if sent.is_err() {
            return Err(Fault::lost());
        }
        match told.recv_timeout(self.patience) {
            Ok(done) => done,
            Err(RecvTimeoutError::Timeout) => Err(silent()),
            Err(RecvTimeoutError::Disconnected) => Err(Fault::lost()),
        }
    }
}

/// Frees a place when it goes, however the work ended.
struct Free(Arc<AtomicBool>);

impl Drop for Free {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Source for Apart {
    fn first(&mut self) -> Done<Vec<u8>> {
        self.soon(|source| source.first())
    }

    fn list(&mut self, path: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        let Some(free) = self.take() else {
            return Err(silent());
        };
        let (tell, told) = channel::<Result<Vec<Entry>, Done<()>>>();
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, path) = (stop.clone(), path.to_vec());
        let sent = self.ask.send(Box::new(move |source| {
            let end = source.list(&path, &mut |batch| {
                !stopped.load(Ordering::SeqCst) && tell.send(Ok(batch)).is_ok()
            });
            drop(free);
            let _ = tell.send(Err(end));
        }));
        if sent.is_err() {
            return Err(Fault::lost());
        }
        let mut wanted = true;
        loop {
            match told.recv_timeout(self.patience) {
                Ok(Ok(batch)) => {
                    if wanted && !each(batch) {
                        // The rest is not wanted, and the place is free for the next call once it has heard so.
                        wanted = false;
                        stop.store(true, Ordering::SeqCst);
                    }
                }
                Ok(Err(end)) => return if wanted { end } else { Ok(()) },
                Err(RecvTimeoutError::Timeout) => {
                    stop.store(true, Ordering::SeqCst);
                    return Err(silent());
                }
                Err(RecvTimeoutError::Disconnected) => return Err(Fault::lost()),
            }
        }
    }

    fn facts(&mut self, path: &[u8]) -> Done<Entry> {
        let path = path.to_vec();
        self.soon(move |source| source.facts(&path))
    }

    fn read(&mut self, path: &[u8], at: u64, most: usize) -> Done<Vec<u8>> {
        let path = path.to_vec();
        self.soon(move |source| source.read(&path, at, most))
    }

    fn make_file(&mut self, path: &[u8]) -> Done<()> {
        let path = path.to_vec();
        self.soon(move |source| source.make_file(&path))
    }

    fn write(&mut self, path: &[u8], at: u64, bytes: &[u8]) -> Done<()> {
        let (path, bytes) = (path.to_vec(), bytes.to_vec());
        self.soon(move |source| source.write(&path, at, &bytes))
    }

    fn close(&mut self) -> Done<()> {
        self.soon(|source| source.close())
    }

    fn make_folder(&mut self, path: &[u8]) -> Done<()> {
        let path = path.to_vec();
        self.soon(move |source| source.make_folder(&path))
    }

    fn rename(&mut self, from: &[u8], to: &[u8]) -> Done<()> {
        let (from, to) = (from.to_vec(), to.to_vec());
        self.soon(move |source| source.rename(&from, &to))
    }

    fn delete(&mut self, path: &[u8], folder: bool) -> Done<()> {
        let path = path.to_vec();
        self.soon(move |source| source.delete(&path, folder))
    }

    fn recycle(&mut self, path: &[u8]) -> Done<()> {
        let path = path.to_vec();
        self.soon(move |source| source.recycle(&path))
    }

    fn room(&mut self, path: &[u8]) -> Option<u64> {
        let path = path.to_vec();
        self.soon(move |source| Ok(source.room(&path))).ok()?
    }

    fn mark_foreign(&mut self, path: &[u8]) {
        let path = path.to_vec();
        let _ = self.soon(move |source| {
            source.mark_foreign(&path);
            Ok(())
        });
    }

    /// Only the way to it is asked for here. The window itself is waited for by whoever wanted it, without this
    /// place and without a limit: a person answers it.
    fn signer(&mut self, path: &[u8]) -> Done<Signer> {
        let path = path.to_vec();
        self.soon(move |source| source.signer(&path))
    }
}

/// What the system knows of shares. The tests have a made-up one.
pub(crate) trait System: Send + Sync {
    /// The names of the shares of a computer, where the system tells them.
    fn shares(&self, computer: &str) -> Done<Vec<String>>;
    /// The folder of this computer's own file system as which a share is reached.
    fn folder(&self, computer: &str, share: &str) -> Done<PathBuf>;
    /// The system asks in its own window who somebody is, where it has to.
    fn sign_in(&self, computer: &str, share: &str) -> Done<()>;
}

/// The system that Xiu runs on.
#[cfg(not(test))]
struct Own;

#[cfg(not(test))]
impl System for Own {
    fn shares(&self, computer: &str) -> Done<Vec<String>> {
        Ok(xiu_core::shares::of(computer)?)
    }

    fn folder(&self, computer: &str, share: &str) -> Done<PathBuf> {
        xiu_core::shares::folder(computer, share).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotConnected => Fault::new(Why::Unsupported, MISSING),
            _ => e.into(),
        })
    }

    fn sign_in(&self, computer: &str, share: &str) -> Done<()> {
        xiu_core::shares::sign_in(computer, share).map_err(|e| match e.kind() {
            std::io::ErrorKind::Unsupported => {
                Fault::new(Why::Unsupported, "The system has no way to sign in here.")
            }
            _ => e.into(),
        })
    }
}

/// No test asks the system of who runs it for its connections, or another computer for anything.
#[cfg(test)]
struct Nowhere;

#[cfg(test)]
impl System for Nowhere {
    fn shares(&self, _: &str) -> Done<Vec<String>> {
        Err(Fault::new(Why::Unsupported, MISSING))
    }

    fn folder(&self, _: &str, _: &str) -> Done<PathBuf> {
        Err(Fault::new(Why::Unsupported, MISSING))
    }

    fn sign_in(&self, _: &str, _: &str) -> Done<()> {
        Err(Fault::new(Why::Unsupported, MISSING))
    }
}

fn no_folder() -> Fault {
    Fault::new(Why::NotFound, "This is no folder of a share.")
}

fn fixed<T>() -> Done<T> {
    let words = "A share itself is made and taken away on its own computer.";
    Err(Fault::new(Why::Denied, words))
}

/// The share and the folders below it that a path names. A name is only text: one that could mean anything but one
/// step down, here or to the system, is no path.
fn steps(path: &[u8]) -> Done<Vec<&str>> {
    let text = std::str::from_utf8(path).map_err(|_| no_folder())?;
    let below = text.strip_prefix('/').ok_or_else(no_folder)?;
    let below = below.strip_suffix('/').unwrap_or(below);
    if below.is_empty() {
        return Ok(Vec::new());
    }
    let steps: Vec<&str> = below.split('/').collect();
    let good = steps.iter().all(|step| is_share_step(step));
    good.then_some(steps).ok_or_else(no_folder)
}

/// A link that the other computer laid out of its share would lead into this computer.
#[cfg(not(windows))]
fn led_out() -> Fault {
    let words = "A link that leads out of its share is not followed.";
    Fault::new(Why::Denied, words)
}

/// The names that are no folders on such a computer, but its ways to talk to programs.
fn no_share(name: &str) -> bool {
    ["pipe", "mailslot", "ipc$"].contains(&name.to_lowercase().as_str())
}

/// The folder of a share on Linux, held open: whatever becomes of its name meanwhile, it stays this folder.
#[cfg(target_os = "linux")]
mod reach {
    use super::*;
    use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};
    use std::collections::VecDeque;
    use std::os::fd::{AsRawFd, OwnedFd};

    pub(super) type Root = OwnedFd;

    /// The folders that the last paths lie in. A path is used at once, and no call needs more than two.
    #[derive(Default)]
    pub(super) struct Held(VecDeque<OwnedFd>);

    const KEPT: usize = 4;

    fn folder() -> OFlags {
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC
    }

    pub(super) fn root(folder_of_share: &Path) -> Done<Root> {
        let done = open(folder_of_share, folder(), Mode::empty());
        Ok(done.map_err(std::io::Error::from)?)
    }

    /// The system itself goes down from the folder of the share, and says no where a step leads out of it. So
    /// there is no moment between looking and going in which the other computer could turn a folder into a link.
    /// What comes back names the folder by the hold on it, and in it the last step, which no call follows.
    pub(super) fn path(
        root: &Root,
        below: &[&str],
        itself: bool,
        held: &mut Held,
    ) -> Done<PathBuf> {
        let (above, last) = match below.split_last() {
            Some((last, above)) if !itself => (above, *last),
            _ => (below, "."),
        };
        let inside = match above.is_empty() {
            true => ".".to_owned(),
            false => above.join("/"),
        };
        let within = ResolveFlags::BENEATH | ResolveFlags::NO_MAGICLINKS;
        let hold = openat2(root, inside, folder(), Mode::empty(), within).map_err(|e| {
            match e == rustix::io::Errno::XDEV {
                true => led_out(),
                false => std::io::Error::from(e).into(),
            }
        })?;
        let path = format!("/proc/self/fd/{}/{last}", hold.as_raw_fd());
        held.0.push_back(hold);
        if held.0.len() > KEPT {
            held.0.pop_front();
        }
        Ok(PathBuf::from(path))
    }
}

/// On Windows a share has the system's own path. Windows itself follows no link that another computer lays to
/// this one.
#[cfg(windows)]
mod reach {
    use super::*;

    pub(super) type Root = PathBuf;

    #[derive(Default)]
    pub(super) struct Held(());

    pub(super) fn root(folder_of_share: &Path) -> Done<Root> {
        Ok(folder_of_share.to_owned())
    }

    pub(super) fn path(root: &Root, below: &[&str], _: bool, _: &mut Held) -> Done<PathBuf> {
        let mut whole = root.clone();
        whole.extend(below);
        Ok(whole)
    }
}

/// Elsewhere every link on the way is followed first, and the path must still be in its share then.
#[cfg(not(any(windows, target_os = "linux")))]
mod reach {
    use super::*;

    pub(super) type Root = PathBuf;

    #[derive(Default)]
    pub(super) struct Held(());

    pub(super) fn root(folder_of_share: &Path) -> Done<Root> {
        Ok(std::fs::canonicalize(folder_of_share)?)
    }

    pub(super) fn path(root: &Root, below: &[&str], itself: bool, _: &mut Held) -> Done<PathBuf> {
        let mut whole = root.clone();
        whole.extend(below);
        let checked = match itself {
            true => Some(whole.as_path()),
            false => whole.parent().filter(|_| !below.is_empty()),
        };
        if let Some(checked) = checked
            && !std::fs::canonicalize(checked)?.starts_with(root)
        {
            return Err(led_out());
        }
        Ok(whole)
    }
}

/// The folders of the shares of `computer`, as the system has them. A path that ends in `/` is the folder itself,
/// as for a list of it; any other is a name in the folder above, and is not followed where it is a link.
fn map(computer: String, system: Arc<dyn System>) -> Map {
    let mut roots: HashMap<String, reach::Root> = HashMap::new();
    let mut held = reach::Held::default();
    Box::new(move |path| {
        let itself = path.ends_with(b"/");
        let steps = steps(path)?;
        let Some((share, below)) = steps.split_first() else {
            return Err(no_folder());
        };
        if no_share(share) {
            return Err(no_folder());
        }
        let key = share.to_lowercase();
        if !roots.contains_key(&key) {
            let root = reach::root(&system.folder(&computer, share)?)?;
            roots.insert(key.clone(), root);
        }
        reach::path(&roots[&key], below, itself, &mut held)
    })
}

/// The shares of one computer as one place: at its top their names, below each its folders.
pub(crate) struct Shares {
    computer: String,
    system: Arc<dyn System>,
    local: Local,
}

impl Shares {
    pub(crate) fn new(computer: &str, system: Arc<dyn System>) -> Self {
        Self {
            computer: computer.to_owned(),
            local: Local::through(map(computer.to_owned(), system.clone())),
            system,
        }
    }

    /// Only what lies in a share can be made, renamed or deleted.
    fn inner(path: &[u8]) -> Done<()> {
        match steps(path)?.len() {
            0 | 1 => fixed(),
            _ => Ok(()),
        }
    }
}

fn share_entry(name: &str) -> Entry {
    Entry {
        name: name.as_bytes().to_vec(),
        kind: Kind::Folder,
        size: None,
        time: None,
        rights: None,
        // As Windows marks those that it does not show.
        hidden: name.ends_with('$'),
    }
}

impl Source for Shares {
    fn first(&mut self) -> Done<Vec<u8>> {
        Ok(b"/".to_vec())
    }

    fn list(&mut self, path: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        let steps = steps(path)?;
        if steps.is_empty() {
            let names = self.system.shares(&self.computer)?;
            let good = names.iter().filter(|name| is_share_step(name));
            each(good.map(|name| share_entry(name)).collect());
            return Ok(());
        }
        // The folder itself, and not a name in the one above it.
        let folder = [path.strip_suffix(b"/").unwrap_or(path), b"/"].concat();
        self.local.list(&folder, each)
    }

    fn facts(&mut self, path: &[u8]) -> Done<Entry> {
        match steps(path)?.as_slice() {
            [] => Ok(share_entry(&self.computer)),
            [share] => {
                let share = share_entry(share);
                // Whether it is there, and no more: the top of a share is a folder whatever it says.
                self.local.facts(path).map(|_| share)
            }
            _ => self.local.facts(path),
        }
    }

    fn read(&mut self, path: &[u8], at: u64, most: usize) -> Done<Vec<u8>> {
        Self::inner(path)?;
        self.local.read(path, at, most)
    }

    fn make_file(&mut self, path: &[u8]) -> Done<()> {
        Self::inner(path)?;
        self.local.make_file(path)
    }

    fn write(&mut self, path: &[u8], at: u64, bytes: &[u8]) -> Done<()> {
        Self::inner(path)?;
        self.local.write(path, at, bytes)
    }

    fn close(&mut self) -> Done<()> {
        self.local.close()
    }

    fn make_folder(&mut self, path: &[u8]) -> Done<()> {
        Self::inner(path)?;
        self.local.make_folder(path)
    }

    fn rename(&mut self, from: &[u8], to: &[u8]) -> Done<()> {
        Self::inner(from)?;
        Self::inner(to)?;
        self.local.rename(from, to)
    }

    fn delete(&mut self, path: &[u8], folder: bool) -> Done<()> {
        Self::inner(path)?;
        self.local.delete(path, folder)
    }

    fn room(&mut self, path: &[u8]) -> Option<u64> {
        let steps = steps(path).ok()?;
        // Of the share, which is there whatever has become of the folder.
        let share = steps.first()?;
        self.local.room(format!("/{share}").as_bytes())
    }

    fn signer(&mut self, path: &[u8]) -> Done<Signer> {
        let steps = steps(path)?;
        // Without a share, the one that every such computer has for the list of the others.
        let share = steps.first().copied().unwrap_or("IPC$").to_owned();
        let (system, computer) = (self.system.clone(), self.computer.clone());
        Ok(Box::new(move || system.sign_in(&computer, &share)))
    }
}

/// The address of a computer with shares, without a path. One computer is one place however its name is written.
pub(crate) fn address(computer: &str) -> String {
    format!("smb://{}", computer.to_lowercase())
}

fn system() -> Arc<dyn System> {
    #[cfg(test)]
    return Arc::new(Nowhere);
    #[cfg(not(test))]
    Arc::new(Own)
}

/// The shares of a computer. Nothing is asked before somebody looks.
pub(crate) fn link(computer: &str) -> Link {
    let shares = Shares::new(computer, system());
    Link::new(
        Box::new(Apart::new(Box::new(shares), PATIENCE)),
        &address(computer),
    )
}

#[cfg(test)]
#[path = "share_tests.rs"]
mod tests;
