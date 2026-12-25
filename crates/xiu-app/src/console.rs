//! Printing from a GUI program. A release build on Windows is a windows-subsystem program: it
//! starts with no console, so `--version`, `--help` and a snapshot's words would go nowhere. When
//! its standard output goes nowhere it attaches to the console of the terminal it was started
//! from (AttachConsole(ATTACH_PARENT_PROCESS)); when it was redirected (to a file, a pipe) it is
//! left as it is. Elsewhere, and in a debug build (a console program), there is nothing to do.

/// Makes standard output and error reach the terminal Xiu was started from, if any.
#[cfg(windows)]
pub fn attach_to_terminal() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    // SAFETY: GetStdHandle only reads this process's standard handle.
    let out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if out.is_null() || out == INVALID_HANDLE_VALUE {
        // SAFETY: attaching to the parent's console has no argument but its fixed value; it fails
        // harmlessly (nothing printed) when the parent has no console or one is attached already
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
pub fn attach_to_terminal() {}

/// Prints a line to standard output; a closed or missing one is not an error.
pub fn say(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}");
    let _ = out.flush();
}

/// Prints a line to standard error; a closed or missing one is not an error.
pub fn complain(text: &str) {
    use std::io::Write;
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{text}");
    let _ = err.flush();
}
