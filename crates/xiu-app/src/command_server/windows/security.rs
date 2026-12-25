//! Only the token from the last pipe read identifies the caller. Never use a client PID.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, RevertToSelf,
    SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, SecurityIdentification, SetKernelObjectSecurity,
    TOKEN_APPCONTAINER_INFORMATION, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TOKEN_USER, TokenAppContainerSid, TokenElevation, TokenImpersonationLevel, TokenIntegrityLevel,
    TokenSessionId, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA,
    SYNCHRONIZE,
};
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::SystemServices::SECURITY_MANDATORY_MEDIUM_RID;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken,
};
use xiu_command::Caller;

pub(super) const CLIENT_ACCESS: u32 =
    FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Local(PSECURITY_DESCRIPTOR);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: both Convert* functions return a single allocation owned by LocalFree.
        unsafe {
            LocalFree(self.0);
        }
    }
}

/// SAFETY: sid must be a valid OS-provided SID.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: the SID is live and the out pointer receives a NUL-terminated UTF-16 string.
    unsafe {
        checked(ConvertSidToStringSidW(sid, &mut text))?;
        let _free = Local(text.cast());
        let mut n = 0;
        while *text.add(n) != 0 {
            n += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            text, n,
        )))
    }
}

#[derive(Clone)]
pub(super) struct Identity {
    sid: String,
    session: u32,
    integrity: u32,
    elevated: bool,
    container: bool,
}

// TOKEN_USER, TOKEN_MANDATORY_LABEL and TOKEN_APPCONTAINER_INFORMATION each carry one SID
// stored immediately after their fixed header. Keep that memory in place until copied.
#[repr(C)]
struct WithSid<T> {
    header: T,
    bytes: [u8; SECURITY_MAX_SID_SIZE as usize],
}

impl<T: Default> Default for WithSid<T> {
    fn default() -> Self {
        Self {
            header: T::default(),
            bytes: [0; SECURITY_MAX_SID_SIZE as usize],
        }
    }
}

// SAFETY: match the OS output type for class and keep any internal SID pointers in place.
unsafe fn query<T>(token: HANDLE, class: TOKEN_INFORMATION_CLASS, value: &mut T) -> io::Result<()> {
    let mut used = 0;
    checked(unsafe {
        GetTokenInformation(
            token,
            class,
            std::ptr::from_mut(value).cast(),
            size_of::<T>() as u32,
            &mut used,
        )
    })
}

impl Identity {
    pub(super) fn window() -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: query-only handle returned on success, closed by OwnedHandle.
        unsafe {
            checked(OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY,
                &mut token,
            ))?;
            Self::read(OwnedHandle::from_raw_handle(token))
        }
    }

    fn read(token: OwnedHandle) -> io::Result<Self> {
        let handle = token.as_raw_handle();
        let mut user = WithSid::<TOKEN_USER>::default();
        let mut label = WithSid::<TOKEN_MANDATORY_LABEL>::default();
        let mut app = WithSid::<TOKEN_APPCONTAINER_INFORMATION>::default();
        let mut session = 0u32;
        let mut elevation = 0u32;
        // SAFETY: the matching structures live through all SID accesses. Session and
        // TOKEN_ELEVATION are each one DWORD. Check TokenAppContainerSid directly since
        // TokenIsAppContainer alone is insufficient on an identification token.
        unsafe {
            query(handle, TokenUser, &mut user)?;
            query(handle, TokenSessionId, &mut session)?;
            query(handle, TokenIntegrityLevel, &mut label)?;
            query(handle, TokenElevation, &mut elevation)?;
            query(handle, TokenAppContainerSid, &mut app)?;
            let sid = label.header.Label.Sid;
            let count = *GetSidSubAuthorityCount(sid);
            if count == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(Self {
                sid: sid_text(user.header.User.Sid)?,
                session,
                integrity: *GetSidSubAuthority(sid, u32::from(count - 1)),
                elevated: elevation != 0,
                container: !app.header.TokenAppContainer.is_null(),
            })
        }
    }

    pub(super) fn caller(&self, pipe: HANDLE) -> io::Result<Caller> {
        let token = client_token(pipe)?;
        let mut level = 0i32;
        // SAFETY: TokenImpersonationLevel is a SECURITY_IMPERSONATION_LEVEL (i32).
        unsafe {
            query(token.as_raw_handle(), TokenImpersonationLevel, &mut level)?;
        }
        if level != SecurityIdentification {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(self.compare(&Self::read(token)?))
    }

    fn compare(&self, client: &Self) -> Caller {
        Caller {
            account_matches: client.sid == self.sid,
            same_session: client.session == self.session,
            integrity_at_least_window: !client.container
                && client.integrity >= SECURITY_MANDATORY_MEDIUM_RID as u32
                && client.integrity >= self.integrity
                && (!self.elevated || client.elevated),
            window_session_is_admin: false,
        }
    }
}

/// Capture only a query handle. Revert *before* reading the token and before handling
/// either success or failure, so no command or even allocation runs impersonated.
fn client_token(pipe: HANDLE) -> io::Result<OwnedHandle> {
    let mut token = null_mut();
    // SAFETY: a connected server handle after a read. OpenAsSelf permits identification
    // level. No early returns between successful impersonation and reversion.
    unsafe {
        checked(ImpersonateNamedPipeClient(pipe))?;
        let opened = checked(OpenThreadToken(
            GetCurrentThread(),
            TOKEN_QUERY,
            1,
            &mut token,
        ));
        if RevertToSelf() == 0 {
            // Continuing under the caller's security context would be unsafe.
            std::process::abort();
        }
        opened?;
        Ok(OwnedHandle::from_raw_handle(token))
    }
}

pub(super) struct Descriptor(Local);

impl Descriptor {
    fn sddl(owner: &Identity, mask: u32) -> String {
        let label = if owner.elevated {
            "S:(ML;;NW;;;HI)"
        } else {
            ""
        };
        format!("O:{0}D:P(A;;0x{mask:08x};;;{0}){label}", owner.sid)
    }

    fn new(owner: &Identity, mask: u32) -> io::Result<Self> {
        let sddl = super::wide(&Self::sddl(owner, mask));
        let mut raw = null_mut();
        // SAFETY: NUL-terminated SDDL, allocation returned to Local.
        unsafe {
            checked(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut raw,
                null_mut(),
            ))?;
        }
        Ok(Self(Local(raw)))
    }

    /// Win32 requires FILE_CREATE_PIPE_INSTANCE (also FILE_APPEND_DATA) to create replicas.
    /// Only the account has that right during setup, before any worker runs.
    pub(super) fn bootstrap(owner: &Identity) -> io::Result<Self> {
        Self::new(owner, FILE_GENERIC_READ | FILE_GENERIC_WRITE)
    }

    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: 0,
        }
    }

    /// All instances share the kernel object's security descriptor. No generic write
    /// or append on the serving DACL. Retain the original mandatory label.
    pub(super) fn seal(owner: &Identity, first: HANDLE) -> io::Result<()> {
        let descriptor = Self::new(owner, CLIENT_ACCESS)?;
        // SAFETY: the first handle has WRITE_DAC and the descriptor remains live.
        checked(unsafe {
            SetKernelObjectSecurity(
                first,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor.0.0,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, GetAce, GetSecurityDescriptorControl, SE_DACL_PROTECTED,
    };
    use windows_sys::Win32::Storage::FileSystem::FILE_CREATE_PIPE_INSTANCE;
    use windows_sys::Win32::System::SystemServices::{
        ACCESS_ALLOWED_ACE_TYPE, SECURITY_MANDATORY_HIGH_RID,
    };
    use xiu_command::{Rating, check};

    #[test]
    fn actual_dacl_grants_only_owner_data_access() {
        let owner = Identity::window().unwrap();
        let name = super::super::address().unwrap();
        for pipe in super::super::instances(&name).unwrap() {
            let mut sd = null_mut();
            let mut acl = null_mut();
            let mut control = 0;
            let mut revision = 0;
            let mut ace = null_mut();
            // SAFETY: GetSecurityInfo returns a complete descriptor. The ACL and its
            // sole ACE are valid until LocalFree. Inspect the actual object on every handle.
            unsafe {
                let result = GetSecurityInfo(
                    pipe.file.as_raw_handle(),
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    &mut acl,
                    null_mut(),
                    &mut sd,
                );
                assert_eq!(result, 0);
                let _free = Local(sd);
                checked(GetSecurityDescriptorControl(
                    sd,
                    &mut control,
                    &mut revision,
                ))
                .unwrap();
                assert_ne!(control & SE_DACL_PROTECTED, 0);
                assert!(!acl.is_null());
                assert_eq!((*acl).AceCount, 1);
                checked(GetAce(acl, 0, &mut ace)).unwrap();
                let allow = ace.cast::<ACCESS_ALLOWED_ACE>();
                assert_eq!((*allow).Header.AceType as u32, ACCESS_ALLOWED_ACE_TYPE);
                assert_eq!(
                    (*allow).Mask,
                    FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE
                );
                assert_eq!((*allow).Mask & FILE_CREATE_PIPE_INSTANCE, 0);
                assert_eq!(
                    sid_text((&raw mut (*allow).SidStart).cast()).unwrap(),
                    owner.sid
                );
            }
        }
    }

    #[test]
    fn token_policy_and_mandatory_label() {
        let mut window = Identity {
            sid: "account".into(),
            session: 1,
            integrity: SECURITY_MANDATORY_MEDIUM_RID as u32,
            elevated: false,
            container: false,
        };
        assert!(check(Rating::Act, window.compare(&window)));
        let mut client = window.clone();
        client.sid = "other".into();
        assert!(!check(Rating::Query, window.compare(&client)));
        client = window.clone();
        client.session = 0;
        assert!(check(Rating::Query, window.compare(&client)));
        assert!(!check(Rating::Act, window.compare(&client)));
        client = window.clone();
        client.container = true;
        assert!(!check(Rating::Query, window.compare(&client)));
        client = window.clone();
        client.integrity -= 1;
        assert!(!check(Rating::Query, window.compare(&client)));
        assert!(!check(Rating::Query, client.compare(&client)));
        assert!(!Descriptor::sddl(&window, CLIENT_ACCESS).contains("S:"));
        window.elevated = true;
        window.integrity = SECURITY_MANDATORY_HIGH_RID as u32;
        assert!(Descriptor::sddl(&window, CLIENT_ACCESS).ends_with("S:(ML;;NW;;;HI)"));
        client = window.clone();
        client.integrity = SECURITY_MANDATORY_MEDIUM_RID as u32;
        assert!(!check(Rating::Query, window.compare(&client)));
        client = window.clone();
        client.elevated = false;
        assert!(!check(Rating::Query, window.compare(&client)));
        assert!(check(Rating::Act, window.compare(&window)));
        assert!(!check(Rating::Log, window.compare(&window)));
    }
}
