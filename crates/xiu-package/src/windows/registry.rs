//! The keys of the user's own part of the registry (HKEY_CURRENT_USER), as the installation sees them.

use std::collections::BTreeMap;
use std::io;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Number(u32),
    /// A kind that is never written here.
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Key {
    /// By name; the default value has the name "".
    pub values: BTreeMap<String, Value>,
    /// How many keys are below it.
    pub keys: usize,
}

impl Key {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.keys == 0
    }
}

/// Key names are below HKEY_CURRENT_USER, their parts joined by `\`.
pub trait Registry {
    fn key(&self, key: &str) -> io::Result<Option<Key>>;
    /// Writes one value; makes the key if it is not there.
    fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()>;
    fn remove_value(&mut self, key: &str, name: &str) -> io::Result<()>;
    /// Removes a key that is empty.
    fn remove_key(&mut self, key: &str) -> io::Result<()>;
}

#[cfg(windows)]
pub use real::User;

#[cfg(windows)]
mod real {
    //! No test uses this: it is the registry of the user who runs it.
    use super::{Key, Registry, Value};
    use std::io;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, WIN32_ERROR,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
        REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW, RegEnumValueW,
        RegOpenKeyExW, RegQueryInfoKeyW, RegSetValueExW,
    };

    pub struct User;

    struct Open(HKEY);

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: opened by one of the functions below and closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn check(code: WIN32_ERROR) -> io::Result<()> {
        match code {
            ERROR_SUCCESS => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    fn open(key: &str, rights: u32) -> io::Result<Option<Open>> {
        let mut found = null_mut();
        // SAFETY: the name ends with a zero; `found` receives the handle.
        let code =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, rights, &mut found) };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code)?;
        Ok(Some(Open(found)))
    }

    impl Registry for User {
        fn key(&self, key: &str) -> io::Result<Option<Key>> {
            let Some(open) = open(key, KEY_READ)? else {
                return Ok(None);
            };
            let mut found = Key::default();
            let mut keys = 0;
            // SAFETY: an open key; only the number of its keys is asked for.
            check(unsafe {
                RegQueryInfoKeyW(
                    open.0,
                    null_mut(),
                    null_mut(),
                    null(),
                    &mut keys,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            })?;
            found.keys = keys as usize;
            // the longest name there can be, and more than any value that is written here
            let mut name = vec![0u16; 16384];
            let mut data = vec![0u8; 65536];
            for index in 0.. {
                let (mut name_len, mut size, mut kind) = (name.len() as u32, data.len() as u32, 0);
                // SAFETY: both buffers live through the call and are as long as said.
                let code = unsafe {
                    RegEnumValueW(
                        open.0,
                        index,
                        name.as_mut_ptr(),
                        &mut name_len,
                        null(),
                        &mut kind,
                        data.as_mut_ptr(),
                        &mut size,
                    )
                };
                if code == ERROR_NO_MORE_ITEMS {
                    break;
                }
                let value = if code == ERROR_MORE_DATA {
                    Value::Other
                } else {
                    check(code)?;
                    read(kind, &data[..size as usize])
                };
                found
                    .values
                    .insert(String::from_utf16_lossy(&name[..name_len as usize]), value);
            }
            Ok(Some(found))
        }

        fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
            let (kind, data): (_, Vec<u8>) = match value {
                Value::Text(text) => (
                    REG_SZ,
                    wide(text).iter().flat_map(|u| u.to_le_bytes()).collect(),
                ),
                Value::Number(number) => (REG_DWORD, number.to_le_bytes().into()),
                Value::Other => return Err(io::ErrorKind::InvalidInput.into()),
            };
            let mut made = null_mut();
            // SAFETY: the name ends with a zero; `made` receives the handle.
            check(unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    wide(key).as_ptr(),
                    0,
                    null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    null(),
                    &mut made,
                    null_mut(),
                )
            })?;
            let made = Open(made);
            // SAFETY: an open key; the name ends with a zero; the data is as long as said.
            check(unsafe {
                RegSetValueExW(
                    made.0,
                    wide(name).as_ptr(),
                    0,
                    kind,
                    data.as_ptr(),
                    data.len() as u32,
                )
            })
        }

        fn remove_value(&mut self, key: &str, name: &str) -> io::Result<()> {
            let open = open(key, KEY_SET_VALUE)?.ok_or(io::ErrorKind::NotFound)?;
            // SAFETY: an open key; the name ends with a zero.
            check(unsafe { RegDeleteValueW(open.0, wide(name).as_ptr()) })
        }

        fn remove_key(&mut self, key: &str) -> io::Result<()> {
            // RegDeleteKeyW takes the values with it
            if !self.key(key)?.ok_or(io::ErrorKind::NotFound)?.is_empty() {
                return Err(io::ErrorKind::DirectoryNotEmpty.into());
            }
            // SAFETY: the name ends with a zero.
            check(unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(key).as_ptr()) })
        }
    }

    fn read(kind: u32, data: &[u8]) -> Value {
        match (kind, data) {
            (REG_SZ, data) => {
                let units = data.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b));
                let units: Vec<u16> = units.take_while(|u| *u != 0).collect();
                String::from_utf16(&units).map_or(Value::Other, Value::Text)
            }
            (REG_DWORD, &[a, b, c, d]) => Value::Number(u32::from_le_bytes([a, b, c, d])),
            _ => Value::Other,
        }
    }

    #[test]
    fn values_are_read_by_their_kind() {
        assert_eq!(
            read(REG_SZ, &[0x41, 0, 0, 0, 9, 9]),
            Value::Text("A".into())
        );
        assert_eq!(read(REG_SZ, &[0x41, 0]), Value::Text("A".into()));
        assert_eq!(read(REG_SZ, &[0, 0xd8, 0, 0]), Value::Other);
        assert_eq!(read(REG_DWORD, &[1, 2, 0, 0]), Value::Number(513));
        assert_eq!(read(REG_DWORD, &[1]), Value::Other);
        assert_eq!(read(3, &[1]), Value::Other);
    }
}
