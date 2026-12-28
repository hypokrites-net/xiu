//! A folder of another computer as a folder or a drive of this one, through the `sshfs` program of the system. Xiu brings
//! none. It runs in a tab like any other program, asks there what it has to ask, and lets go when the tab closes.
use super::*;
use std::ffi::OsStr;
use std::path::Path;
use xiu_core::profiles::Profile;
use xiu_core::session_url::resolve;

pub(super) const MISSING: &str = "This needs the program sshfs, and it is not on this computer. Xiu does not bring it. On Linux it is the package sshfs, on Windows it is SSHFS-Win together with WinFsp.";

/// What holds a folder of another computer here.
pub(crate) struct Attached {
    /// Of the other computer, without a path.
    pub address: String,
    /// The tab in which the program runs.
    tab: u64,
}

/// The program, where the system has it. `path` is the PATH, and only whole folders in it count.
fn program(
    path: Option<&OsStr>,
    programs: Option<&OsStr>,
    there: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = if cfg!(windows) { "sshfs.exe" } else { "sshfs" };
    let installed = programs
        .filter(|_| cfg!(windows))
        .map(|programs| Path::new(programs).join(r"SSHFS-Win\bin"));
    let path = path.map(std::env::split_paths).into_iter().flatten();
    installed
        .into_iter()
        .chain(path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|file| there(file))
}

/// The words for the program. What the other computer named is one word of its own, and begins with the name of who
/// logs in, so it is never taken for a switch.
fn words(address: &str, path: &[u8], place: &str) -> Option<Vec<String>> {
    let Ok(Launch::Sftp { args, .. }) = resolve(address) else {
        return None;
    };
    let [.., _, port, _, who] = args.as_slice() else {
        return None;
    };
    let path = std::str::from_utf8(path).ok()?;
    let good = path.starts_with('/') && !path.chars().any(char::is_control);
    good.then(|| {
        vec![
            format!("{who}:{path}"),
            place.to_owned(),
            // In front, so that it ends with its tab.
            "-f".into(),
            "-p".into(),
            port.clone(),
            "-o".into(),
            "StrictHostKeyChecking=ask".into(),
        ]
    })
}

/// The last letter that no drive has. `C` and those before it are never taken.
fn free_letter(taken: &[Vec<u8>]) -> Option<char> {
    let free = |c: &char| {
        let is = |disk: &Vec<u8>| {
            disk.first()
                .is_some_and(|d| d.eq_ignore_ascii_case(&(*c as u8)))
        };
        !taken.iter().any(is)
    };
    ('D'..='Z').rev().find(free)
}

/// Where it is to be on this computer: a free drive letter, or an empty folder below `sshfs` in the home.
fn place(address: &str) -> Result<String, String> {
    if cfg!(windows) {
        return match free_letter(&local::roots()) {
            Some(letter) => Ok(format!("{letter}:")),
            None => Err("Every drive letter is taken.".into()),
        };
    }
    let name = address.split_once("://").map_or(address, |(_, name)| name);
    let folder = local::home()
        .ok_or("This account has no home.")?
        .join("sshfs")
        .join(name.replace([':', '/'], "-"));
    let made = std::fs::create_dir_all(&folder).and_then(|()| folder.read_dir());
    match made.map(|mut inside| inside.next().is_none()) {
        Ok(true) => Ok(folder.to_string_lossy().into_owned()),
        Ok(false) => Err(format!("{} is not empty.", folder.display())),
        Err(e) => Err(format!(
            "{} cannot be used ({}).",
            folder.display(),
            e.kind()
        )),
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// What has ended holds nothing any more.
    pub(super) fn look_after_attached(&mut self) {
        let tabs = &self.surfaces.tabs.order;
        let runs = |held: &Attached| {
            let slot = tabs.iter().find(|slot| slot.id == held.tab);
            slot.is_some_and(|slot| slot.pty.as_ref().is_some_and(|tab| !tab.ended()))
        };
        if let Some(common) = &mut self.html.folders.common {
            common.attached.retain(runs);
        }
    }

    pub(super) fn attach(&mut self, link: &Link, path: &[u8], host: &tabs::Launchers<'_>) {
        let var = |name| std::env::var_os(name);
        let (search, programs) = (var("PATH"), var("ProgramFiles"));
        let found = program(search.as_deref(), programs.as_deref(), &|file| {
            file.is_file()
        });
        let Some(program) = found else {
            self.say_in_folder(MISSING.into());
            return;
        };
        match place(&link.at.address) {
            Ok(place) => self.attach_with(&program, &place, link, path, host),
            Err(words) => self.say_in_folder(words),
        }
    }

    pub(super) fn attach_with(
        &mut self,
        program: &Path,
        place: &str,
        link: &Link,
        path: &[u8],
        host: &tabs::Launchers<'_>,
    ) {
        let Some(args) = words(&link.at.address, path, place) else {
            self.say_in_folder("A folder of this name cannot be attached.".into());
            return;
        };
        let profile = Profile {
            name: format!("{} at {place}", names::plain(link.at.address.as_bytes())),
            program: program.to_string_lossy().into_owned(),
            args,
            ..Default::default()
        };
        let before = self.surfaces.tabs.order.len();
        self.open_unkept(&profile, host);
        let new = self
            .surfaces
            .tabs
            .order
            .last()
            .filter(|_| self.surfaces.tabs.order.len() > before);
        let (Some(slot), Some(common)) = (new, &mut self.html.folders.common) else {
            return;
        };
        if slot.pty.is_some() {
            common.attached.push(Attached {
                address: link.at.address.clone(),
                tab: slot.id,
            });
            self.surfaces.message = Some(format!(
                "It is at {place} as long as this tab is open. Close the tab to take it off."
            ));
        }
    }

    /// Lets go of what is held from this computer.
    pub(super) fn take_off(&mut self, address: &str) {
        let common = self.html.folders.common.as_ref();
        let held = common.and_then(|c| c.attached.iter().find(|a| a.address == address));
        if let Some(tab) = held.map(|held| held.tab) {
            self.close_child(tab);
        }
    }

    pub(super) fn say_in_folder(&mut self, words: String) {
        match self
            .folder_tab()
            .and_then(|id| self.html.folders.tabs.get_mut(&id))
        {
            Some(x) => x.message = Some(words),
            None => self.surfaces.message = Some(words),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_other_computer_names_is_never_a_switch() {
        let all = words("sftp://ada@box.test:2222", b"/a b; -o x", "X:").unwrap();
        assert_eq!(all[..2], ["ada@box.test:/a b; -o x", "X:"]);
        assert_eq!(all[2..5], ["-f", "-p", "2222"]);
        for path in [&b"-oProxyCommand=x"[..], b"", b"/a\nb", b"/\xff"] {
            assert_eq!(words("sftp://ada@box.test", path, "X:"), None);
        }
        assert_eq!(words("ftp://box.test", b"/", "X:"), None);
    }

    #[test]
    fn the_program_is_the_system_s_and_never_one_of_the_folder_one_is_in() {
        let own = if cfg!(windows) { r"D:\bin" } else { "/opt/bin" };
        let path = std::env::join_paths([".", "", own]).unwrap();
        let name = if cfg!(windows) { "sshfs.exe" } else { "sshfs" };
        let found = program(Some(&path), None, &|_| true);
        assert_eq!(found, Some(Path::new(own).join(name)));
        assert_eq!(program(Some(&path), None, &|_| false), None);
        assert_eq!(program(None, None, &|_| true), None);
    }

    #[test]
    fn a_letter_that_a_drive_has_is_not_taken() {
        let disks = [b"C:/".to_vec(), b"z:/".to_vec(), b"Y:/".to_vec()];
        assert_eq!(free_letter(&disks), Some('X'));
        let all: Vec<_> = ('A'..='Z').map(|c| vec![c as u8]).collect();
        assert_eq!(free_letter(&all), None);
    }
}
