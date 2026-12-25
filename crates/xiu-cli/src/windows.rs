use crate::discovery::{Error, Peer, address_id, environment, reachable, select};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::{
    EqualSid, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    SECURITY_MAX_SID_SIZE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenIntegrityLevel,
    TokenIsAppContainer, TokenIsRestricted, TokenSessionId, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA, FindClose, FindFirstFileW,
    FindNextFileW, SECURITY_IDENTIFICATION, SYNCHRONIZE, WIN32_FIND_DATAW,
};
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_ERROR_HANDLE,
    STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

const PREFIX: &str = r"\\.\pipe\liminal-xiu-";

/// A Linux window's address.
pub fn foreign(address: &str) -> bool {
    address.starts_with('/')
}

pub fn connect(
    window: Option<u32>,
    rating: xiu_command::Rating,
) -> Result<(File, Option<u64>), Error> {
    let (inherited, tab) = reachable(environment("XIU_SOCKET")?, environment("XIU_TAB")?, foreign);
    select(
        window,
        rating,
        inherited.as_deref(),
        tab.as_deref(),
        |name| address_id(name, PREFIX, ""),
        list,
        open,
    )
}

fn list() -> io::Result<Vec<String>> {
    let pattern: Vec<_> = format!("{PREFIX}*\0").encode_utf16().collect();
    let mut entry = WIN32_FIND_DATAW::default();
    let mut names = Vec::new();
    // SAFETY: pattern is terminated, entry is writable and the search is closed once.
    unsafe {
        let search = FindFirstFileW(pattern.as_ptr(), &mut entry);
        if search == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        loop {
            let end = entry
                .cFileName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.cFileName.len());
            if let Ok(name) = String::from_utf16(&entry.cFileName[..end]) {
                names.push(format!(r"\\.\pipe\{name}"));
            }
            if FindNextFileW(search, &mut entry) == 0 {
                let e = io::Error::last_os_error();
                FindClose(search);
                return if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    Ok(names)
                } else {
                    Err(e)
                };
            }
        }
    }
}

fn open(name: &str) -> Result<(File, Peer), Error> {
    // GENERIC_WRITE would also ask for FILE_CREATE_PIPE_INSTANCE, denied by the sealed DACL.
    // security_qos_flags supplies SECURITY_SQOS_PRESENT.
    let pipe = OpenOptions::new()
        .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(name)?;
    let peer = identify(&pipe).ok_or_else(Error::refused)?;
    Ok((pipe, peer))
}

// TokenUser embeds a pointer into its own buffer. Populate both buffers in place.
#[repr(C)]
#[derive(Default)]
struct Identity {
    user: TOKEN_USER,
    sid: [u64; (SECURITY_MAX_SID_SIZE as usize).div_ceil(8)],
    session: u32,
    integrity: u32,
    restricted: u32,
    app_container: u32,
}

impl Identity {
    fn accepts_server(&self, server: &Self) -> bool {
        server.integrity >= self.integrity && server.restricted == 0 && server.app_container == 0
    }
}

#[repr(C)]
#[derive(Default)]
struct Label {
    label: TOKEN_MANDATORY_LABEL,
    sid: [u64; (SECURITY_MAX_SID_SIZE as usize).div_ceil(8)],
}

fn identity(process: HANDLE, info: &mut Identity) -> Option<()> {
    let mut raw = null_mut();
    let mut len = 0;
    // SAFETY: query only, with aligned buffers of the sizes passed. The token is owned on success.
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut raw) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(raw);
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            std::ptr::from_mut(info).cast(),
            std::mem::offset_of!(Identity, session) as u32,
            &mut len,
        ) == 0
        {
            return None;
        }
        for (class, value) in [
            (TokenSessionId, &mut info.session),
            (TokenIsRestricted, &mut info.restricted),
            (TokenIsAppContainer, &mut info.app_container),
        ] {
            if GetTokenInformation(
                token.as_raw_handle(),
                class,
                std::ptr::from_mut(value).cast(),
                size_of::<u32>() as u32,
                &mut len,
            ) == 0
            {
                return None;
            }
        }
        let mut label = Label::default();
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            (&raw mut label).cast(),
            size_of::<Label>() as u32,
            &mut len,
        ) == 0
        {
            return None;
        }
        // The kernel returns a mandatory label SID in this buffer. Its last RID is the level.
        let sid = label.label.Label.Sid;
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        info.integrity = *GetSidSubAuthority(sid, last.into());
    }
    Some(())
}

fn identify(pipe: &File) -> Option<Peer> {
    let mut process = 0;
    let mut image = vec![0u16; 32768];
    let mut len = image.len() as u32;
    let (mut ours, mut theirs) = (Identity::default(), Identity::default());
    // SAFETY: all handles remain live through the queries. Both SIDs stay in their original buffers.
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut process) == 0 {
            return None;
        }
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if raw.is_null() {
            return None;
        }
        let server = OwnedHandle::from_raw_handle(raw);
        identity(GetCurrentProcess(), &mut ours)?;
        identity(server.as_raw_handle(), &mut theirs)?;
        if !ours.accepts_server(&theirs) {
            return None;
        }
        if QueryFullProcessImageNameW(server.as_raw_handle(), 0, image.as_mut_ptr(), &mut len) == 0
        {
            return None;
        }
        let path = String::from_utf16(&image[..len as usize]).ok()?;
        Some(Peer {
            process,
            same_user: EqualSid(ours.user.User.Sid, theirs.user.User.Sid) != 0,
            same_session: ours.session == theirs.session,
            expected_image: expected_image(&path),
        })
    }
}

fn expected_image(path: &str) -> bool {
    path.rsplit('\\')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("liminal-xiu.exe"))
}

pub fn size() -> Option<(u16, u16)> {
    console_size(|id| {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        // SAFETY: borrowed standard handle and a writable buffer. Redirection can fail.
        if unsafe { GetConsoleScreenBufferInfo(GetStdHandle(id), &mut info) } != 0 {
            let r = info.srWindow;
            Some(((r.Right - r.Left + 1) as u16, (r.Bottom - r.Top + 1) as u16))
        } else {
            None
        }
    })
}

fn console_size(query: impl FnMut(u32) -> Option<(u16, u16)>) -> Option<(u16, u16)> {
    [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .find_map(query)
}

#[test]
fn exact_image_name() {
    assert!(expected_image(r"X:\bin\Liminal-Xiu.EXE"));
    assert!(!expected_image(r"X:\other-liminal-xiu.exe"));
    assert!(!expected_image(r"X:\liminal-xiu.exe\other.exe"));
}

#[test]
fn server_must_be_unrestricted_and_at_least_as_trusted() {
    let client = Identity {
        integrity: 0x2000,
        ..Identity::default()
    };
    for (integrity, restricted, app_container, expected) in [
        (0x1000, 0, 0, false),
        (0x2000, 0, 0, true),
        (0x3000, 0, 0, true),
        (0x2000, 1, 0, false),
        (0x2000, 0, 1, false),
    ] {
        let server = Identity {
            integrity,
            restricted,
            app_container,
            ..Identity::default()
        };
        assert_eq!(client.accepts_server(&server), expected);
    }
}

#[test]
fn redirected_stdout_uses_stderr_screen_buffer() {
    let mut seen = Vec::new();
    let size = console_size(|id| {
        seen.push(id);
        (id == STD_ERROR_HANDLE).then_some((80, 24))
    });
    assert_eq!(seen, [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]);
    assert_eq!(size, Some((80, 24)));
}

#[test]
fn current_token_supplies_identity_and_integrity() {
    let mut info = Identity {
        integrity: u32::MAX,
        ..Identity::default()
    };
    // SAFETY: this pseudo-handle refers to the running test process.
    identity(unsafe { GetCurrentProcess() }, &mut info).unwrap();
    assert!(!info.user.User.Sid.is_null());
    assert_ne!(info.integrity, u32::MAX);
}
