//! What is installed on Windows, by every name it has there. The steps, the window of the setup and the entries of a
//! user know the program only through this file and `icon`: another program with files of its own takes this crate
//! over by changing the two (`docs/RELEASE.md` says how).

/// The name people read.
pub const NAME: &str = "Liminal Xiu";
/// The same in short, in sentences such as "close Xiu".
pub const SHORT: &str = "Xiu";
pub const PUBLISHER: &str = "The Liminal authors";
/// One line under the shortcut.
pub const ABOUT: &str = "A terminal with tabs";

/// The name of files: the product in the manifest, the folder below a user's programs, and the start of the setup
/// file's name.
pub const ID: &str = "liminal-xiu";
/// The programs of a package, without `.exe`. The last one takes the installation away again.
pub const PROGRAMS: &[&str] = &["liminal-xiu", "xiu", "xiu-package"];
/// The program that the shortcuts and Start open.
pub const PROGRAM: &str = "liminal-xiu.exe";
/// This tool, installed with the program to take it away again.
pub const TOOL: &str = "xiu-package.exe";
pub const ICON: &str = "liminal-xiu.ico";

/// The shortcut's file in the Start menu and on the desktop.
pub const LINK: &str = "Liminal Xiu.lnk";
/// The entry in the list of installed apps, below HKEY_CURRENT_USER.
pub const APPS: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LiminalXiu";
/// The name for the Run box, below HKEY_CURRENT_USER.
pub const RUN_BOX: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths\liminal-xiu.exe";

/// Where the user's own settings are, which no step touches and an uninstall names.
pub const SETTINGS: [&str; 2] = [
    r"%LOCALAPPDATA%\Liminal\Xiu",
    r"HKEY_CURRENT_USER\Software\Liminal\Xiu",
];
