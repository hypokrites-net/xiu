//! What the folder explorer asks of a place that has folders: this computer, an SFTP or an FTP server. Another kind of
//! place is another [`Source`]. A path is bytes with `/` between its steps, as the other computer wrote it: nothing
//! here takes it for text or for a path of this computer.
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// At most so much is asked for or written in one step.
pub(crate) const PIECE: usize = 256 * 1024;

/// The longest name and the longest path that a server is believed, and the most bytes of one list. No real one has more,
/// and without an end a list would take all memory.
pub(crate) const LONG_NAME: usize = 4096;
pub(crate) const LONG_LIST: usize = 256 * 1024 * 1024;

pub(crate) fn endless() -> Fault {
    Fault::other("The server's list of the folder has no end.")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Folder,
    File,
    /// Leads somewhere else. It is never followed when something is copied or deleted.
    Link,
    /// A device, a socket and the like.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: Vec<u8>,
    pub kind: Kind,
    pub size: Option<u64>,
    /// Seconds since 1970.
    pub time: Option<i64>,
    /// As Unix has them, the lowest nine bits and those above.
    pub rights: Option<u32>,
    /// The place itself does not show it at first.
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    NotFound,
    Denied,
    Exists,
    /// The connection has gone. Nothing more can be asked on it.
    Lost,
    /// The name or the password was not taken.
    Login,
    /// The two places are on different disks.
    Across,
    Unsupported,
    Other,
}

/// What went wrong. What another computer said of it is only text, and is cleaned where it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fault {
    pub why: Why,
    pub words: String,
}

impl Fault {
    pub(crate) fn new(why: Why, words: impl Into<String>) -> Self {
        let words = words.into();
        Self { why, words }
    }

    pub(crate) fn other(words: impl Into<String>) -> Self {
        Self::new(Why::Other, words)
    }

    pub(crate) fn lost() -> Self {
        Self::new(Why::Lost, "The connection has ended.")
    }
}

impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Self {
        use io::ErrorKind::*;
        // What Windows says when another computer wants to know who asks: a wrong or missing name or password, an
        // account that may not sign in now, or one that is signed in there under another name.
        const WHO: [i32; 9] = [86, 1219, 1326, 1327, 1328, 1329, 1330, 1331, 2202];
        if cfg!(windows) && e.raw_os_error().is_some_and(|code| WHO.contains(&code)) {
            return Self::new(
                Why::Login,
                "The other computer does not let this account in.",
            );
        }
        let (why, words) = match e.kind() {
            HostUnreachable | NetworkUnreachable | NetworkDown | TimedOut | ConnectionRefused => {
                (Why::Other, "The other computer does not answer.")
            }
            NotFound => (Why::NotFound, "It is not there."),
            PermissionDenied => (Why::Denied, "Access is denied."),
            AlreadyExists => (Why::Exists, "Something of this name is there already."),
            CrossesDevices => (Why::Across, "It is on another disk."),
            DirectoryNotEmpty => (Why::Other, "The folder is not empty."),
            StorageFull => (Why::Other, "The disk is full."),
            ReadOnlyFilesystem => (Why::Denied, "Nothing can be written there."),
            _ => return Self::other(format!("It did not work ({}).", e.kind())),
        };
        Self::new(why, words)
    }
}

pub(crate) type Done<T> = Result<T, Fault>;

pub(crate) trait Source: Send {
    /// Where one is without a path.
    fn first(&mut self) -> Done<Vec<u8>>;
    /// Everything in a folder, some at a time, in no order. `each` says whether to go on.
    fn list(&mut self, path: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()>;
    /// Of the thing itself, not of what a link leads to.
    fn facts(&mut self, path: &[u8]) -> Done<Entry>;
    /// From `at` on, at most `most` bytes. Nothing at the end.
    fn read(&mut self, path: &[u8], at: u64, most: usize) -> Done<Vec<u8>>;
    /// A new empty file. Never one that is there.
    fn make_file(&mut self, path: &[u8]) -> Done<()>;
    fn write(&mut self, path: &[u8], at: u64, bytes: &[u8]) -> Done<()>;
    /// Nothing more is read from or written to a file now. What was written is there after this.
    fn close(&mut self) -> Done<()>;
    fn make_folder(&mut self, path: &[u8]) -> Done<()>;
    /// Never onto something that is there.
    fn rename(&mut self, from: &[u8], to: &[u8]) -> Done<()>;
    /// For good: a file, a link itself, or an empty folder.
    fn delete(&mut self, path: &[u8], folder: bool) -> Done<()>;
    /// Where it can be brought back from.
    fn recycle(&mut self, _path: &[u8]) -> Done<()> {
        Err(Fault::new(
            Why::Unsupported,
            "There is no recycle bin here.",
        ))
    }
    /// Free bytes, where the place tells them.
    fn room(&mut self, _path: &[u8]) -> Option<u64> {
        None
    }
    /// A file came from another computer.
    fn mark_foreign(&mut self, _path: &[u8]) {}
    /// Whether a file has that mark: what comes out of it came from another computer, too.
    fn is_foreign(&mut self, _path: &[u8]) -> bool {
        false
    }
    /// The way to let the system itself ask who somebody is there, in its own window. Nothing of what is typed
    /// there comes here. It is gone only after this call, so that the place is free while a person answers.
    fn signer(&mut self, _path: &[u8]) -> Done<Signer> {
        Err(Fault::new(
            Why::Unsupported,
            "The system has no way to sign in here.",
        ))
    }
}

/// Waits until the window of the system is answered.
pub(crate) type Signer = Box<dyn FnOnce() -> Done<()> + Send>;

/// A place and what the window knows of it without asking it. Clones are the same connection.
#[derive(Clone)]
pub(crate) struct Link {
    source: Arc<Mutex<Box<dyn Source>>>,
    pub at: Arc<At>,
    open: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct At {
    /// The address without a path, `sftp://ada@example.test:22`. Empty is this computer.
    pub address: String,
}

/// A place to which there is no connection yet.
struct Closed;

fn closed<T>() -> Done<T> {
    Err(Fault::new(Why::Login, "There is no connection yet."))
}

impl Source for Closed {
    fn first(&mut self) -> Done<Vec<u8>> {
        closed()
    }

    fn list(&mut self, _: &[u8], _: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        closed()
    }

    fn facts(&mut self, _: &[u8]) -> Done<Entry> {
        closed()
    }

    fn read(&mut self, _: &[u8], _: u64, _: usize) -> Done<Vec<u8>> {
        closed()
    }

    fn make_file(&mut self, _: &[u8]) -> Done<()> {
        closed()
    }

    fn write(&mut self, _: &[u8], _: u64, _: &[u8]) -> Done<()> {
        closed()
    }

    fn close(&mut self) -> Done<()> {
        Ok(())
    }

    fn make_folder(&mut self, _: &[u8]) -> Done<()> {
        closed()
    }

    fn rename(&mut self, _: &[u8], _: &[u8]) -> Done<()> {
        closed()
    }

    fn delete(&mut self, _: &[u8], _: bool) -> Done<()> {
        closed()
    }
}

impl At {
    pub(crate) fn here(&self) -> bool {
        self.address.is_empty()
    }

    /// Whether names there follow the rules of Windows.
    pub(crate) fn windows(&self) -> bool {
        self.here() && cfg!(windows)
    }

    /// A computer with shares, which the system itself reaches.
    pub(crate) fn share(&self) -> bool {
        self.address.starts_with("smb://")
    }

    /// Whether a name there is one that Windows can have, and the same in large letters and small ones.
    pub(crate) fn windows_names(&self) -> bool {
        self.windows() || self.share()
    }

    /// Whether everybody on the way can read it.
    pub(crate) fn not_secret(&self) -> bool {
        self.address.starts_with("ftp://")
    }
}

impl Link {
    pub(crate) fn new(source: Box<dyn Source>, address: &str) -> Self {
        Self {
            source: Arc::new(Mutex::new(source)),
            at: Arc::new(At {
                address: address.into(),
            }),
            open: true,
        }
    }

    /// Before somebody is let in there.
    pub(crate) fn closed(address: &str) -> Self {
        Self {
            open: false,
            ..Self::new(Box::new(Closed), address)
        }
    }

    pub(crate) fn open(&self) -> bool {
        self.open
    }

    /// Others wait meanwhile, so one step is short.
    pub(crate) fn lock(&self) -> MutexGuard<'_, Box<dyn Source>> {
        self.source.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The very connection. To this computer all are one.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source) || (self.at.here() && other.at.here())
    }

    /// The same computer, whatever the connection.
    pub(crate) fn same_place(&self, other: &Self) -> bool {
        self.at == other.at
    }
}

/// `path` with one step more.
pub(crate) fn join(path: &[u8], name: &[u8]) -> Vec<u8> {
    let mut whole = path.to_vec();
    if !whole.is_empty() && !whole.ends_with(b"/") {
        whole.push(b'/');
    }
    whole.extend_from_slice(name);
    whole
}

/// The folder that `path` is in and its last step. None at the top.
pub(crate) fn split(path: &[u8]) -> Option<(&[u8], &[u8])> {
    let path = path.strip_suffix(b"/").unwrap_or(path);
    let at = path.iter().rposition(|b| *b == b'/')?;
    let name = &path[at + 1..];
    // The top of a disk keeps its `/`.
    let top = at == 0 || path[..at].ends_with(b":");
    (!name.is_empty()).then_some((&path[..at + usize::from(top)], name))
}

/// Whether `inner` is `outer` or in it. Windows does not tell large letters from small ones.
pub(crate) fn within(inner: &[u8], outer: &[u8], windows: bool) -> bool {
    let plain = |path: &[u8]| {
        let mut path = match windows {
            true => String::from_utf8_lossy(path).to_lowercase().into_bytes(),
            false => path.to_vec(),
        };
        if !path.ends_with(b"/") {
            path.push(b'/');
        }
        path
    };
    plain(inner).starts_with(&plain(outer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_grows_and_shrinks_by_whole_steps() {
        assert_eq!(join(b"/a", b"b"), b"/a/b");
        assert_eq!(join(b"/", b"b"), b"/b");
        assert_eq!(split(b"/a/b"), Some((&b"/a"[..], &b"b"[..])));
        assert_eq!(split(b"/a"), Some((&b"/"[..], &b"a"[..])));
        assert_eq!(split(b"C:/a"), Some((&b"C:/"[..], &b"a"[..])));
        for top in [&b"/"[..], b"C:/", b""] {
            assert_eq!(split(top), None);
        }
    }

    #[test]
    fn a_folder_is_in_itself_and_not_in_one_that_begins_alike() {
        assert!(within(b"/a", b"/a", false) && within(b"/a/b", b"/a", false));
        assert!(!within(b"/ab", b"/a", false) && !within(b"/A/b", b"/a", false));
        assert!(within(b"C:/A/b", b"c:/a", true));
    }
}
