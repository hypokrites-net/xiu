//! The OS account Xiu runs as, for `whoami`: asked of Windows itself (GetUserNameW), else read
//! from the environment as each OS sets it.

use xiu_core::shell::account_from_env;

pub fn os_account() -> String {
    #[cfg(windows)]
    if let Some(name) = windows_user_name() {
        return name;
    }
    account_from_env(|k| std::env::var(k).ok())
}

#[cfg(windows)]
fn windows_user_name() -> Option<String> {
    use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;
    // an account name is at most 256 characters (UNLEN), with its terminating NUL
    let mut buffer = [0u16; 257];
    let mut len = buffer.len() as u32;
    // SAFETY: `buffer` holds `len` UTF-16 units; the call writes at most that many and sets `len`
    // to the count written, its NUL included.
    let ok = unsafe { GetUserNameW(buffer.as_mut_ptr(), &mut len) };
    if ok == 0 || len == 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&buffer[..(len as usize - 1).min(buffer.len())]);
    let name = name.trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_never_empty() {
        // reads only: who this test runs as
        assert!(!os_account().trim().is_empty());
    }
}
