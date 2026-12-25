//! Who owns the folder of the cache, and who may write to it.
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr,
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SE_FILE_OBJECT,
        },
        *,
    },
    Storage::FileSystem::*,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

fn wide(name: &OsStr) -> io::Result<Vec<u16>> {
    let mut w: Vec<_> = name.encode_wide().collect();
    if w.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    w.push(0);
    Ok(w)
}
struct Descriptor(PSECURITY_DESCRIPTOR);
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
// TOKEN_USER points into its own allocation. Keep that allocation stationary.
fn user_token() -> io::Result<&'static [usize]> {
    static TOKEN: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();
    if let Some(buf) = TOKEN.get() {
        return Ok(buf);
    }
    let buf = read_user_token()?;
    Ok(TOKEN.get_or_init(|| buf))
}
fn read_user_token() -> io::Result<Vec<usize>> {
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut size = 0;
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut size,
        );
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buf.as_mut_ptr().cast(),
            size,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(buf)
    }
}

impl Descriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide = wide(OsStr::new(sddl))?;
        let mut sd = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                1,
                &mut sd,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(sd))
    }
}

fn current_sid_string() -> io::Result<&'static str> {
    static SID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(sid) = SID.get() {
        return Ok(sid);
    }
    let sid = sid_string()?;
    Ok(SID.get_or_init(|| sid))
}
fn sid_string() -> io::Result<String> {
    let token = user_token()?;
    unsafe {
        let mut raw = ptr::null_mut();
        if ConvertSidToStringSidW((*token.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut raw) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _free = Descriptor(raw.cast());
        // The returned SID is a NUL-terminated string allocated by Windows.
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            raw, len,
        )))
    }
}

pub(super) fn create_cache_file(path: &Path) -> io::Result<File> {
    let sid = current_sid_string()?;
    let sd = Descriptor::from_sddl(&format!("O:{sid}D:P(A;;FA;;;{sid})"))?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let path = wide(path.as_os_str())?;
    unsafe {
        let handle = CreateFileW(
            path.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &sa,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_handle(handle))
    }
}

pub(super) fn open_directory(path: &Path, leaf: bool) -> io::Result<File> {
    let file = File::options()
        .access_mode(READ_CONTROL | FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || leaf && !private_acl(&file)?
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

fn private_acl(file: &File) -> io::Result<bool> {
    let token = user_token()?;
    unsafe {
        let (mut acl, mut owner, mut sd) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        let rc = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut sd,
        );
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let _guard = Descriptor(sd);
        let mut control = 0;
        let mut revision = 0;
        if GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0 {
            return Err(io::Error::last_os_error());
        }
        let current = (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if owner.is_null() || EqualSid(owner, current) == 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if acl.is_null() || control & SE_DACL_PROTECTED == 0 {
            return Ok(false);
        }
        for index in 0..(*acl).AceCount {
            let mut raw = ptr::null_mut();
            if GetAce(acl, index.into(), &mut raw) == 0 {
                return Err(io::Error::last_os_error());
            }
            match (*raw.cast::<ACE_HEADER>()).AceType {
                1 => (),
                0 if EqualSid(
                    ptr::addr_of!((*raw.cast::<ACCESS_ALLOWED_ACE>()).SidStart)
                        .cast_mut()
                        .cast(),
                    current,
                ) != 0 => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
}

pub(crate) fn create_cache_dir(path: &Path) -> io::Result<()> {
    create_directory_acl(path, "")
}

pub(super) fn create_directory_acl(path: &Path, grants: &str) -> io::Result<()> {
    let sid = current_sid_string()?;
    let sd = Descriptor::from_sddl(&format!("O:{sid}D:P{grants}(A;OICI;FA;;;{sid})"))?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let name = wide(path.as_os_str())?;
    if unsafe { CreateDirectoryW(name.as_ptr(), &sa) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
pub(super) fn open_file(path: &Path, writable: bool) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .write(writable)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !private_acl(&file)?
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}
