//! Windows' own shell reads the shortcut from a file in a temporary folder. It shows nothing, starts nothing and
//! writes nothing.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows_sys::core::{GUID, HRESULT};

use super::*;

const SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

/// An interface: a pointer to the table of its functions.
struct Com(*mut c_void);

impl Com {
    /// The function at this place of the table.
    ///
    /// # Safety
    /// `F` is the type of that function.
    unsafe fn function<F: Copy>(&self, place: usize) -> F {
        // SAFETY: a live interface starts with its table, which has this place.
        unsafe {
            (*self.0.cast::<*const *const c_void>())
                .add(place)
                .cast::<F>()
                .read()
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: IUnknown::Release, for the one reference that is held.
        unsafe { self.function::<unsafe extern "system" fn(*mut c_void) -> u32>(2)(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

type Text = unsafe extern "system" fn(*mut c_void, *mut u16, i32) -> HRESULT;

/// Target, description, working folder and icon as the shell reads them, and whether it has made shell items of
/// the target, which it starts a program by.
fn read(file: &str) -> ([String; 4], bool) {
    let mut link = null_mut();
    // SAFETY: the ids are of a class and an interface of it.
    let code = unsafe {
        CoCreateInstance(
            &SHELL_LINK,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &LINK_W,
            &mut link,
        )
    };
    assert!(code >= 0, "{code:x}");
    let link = Com(link);
    let mut text = vec![0u16; 1024];
    let shown =
        |t: &[u16]| String::from_utf16(&t[..t.iter().position(|u| *u == 0).unwrap()]).unwrap();
    // SAFETY: the places and types are those of IShellLinkW and IPersistFile in the Windows SDK; every buffer lives
    // through its call and is as long as said.
    unsafe {
        let mut persist = null_mut();
        type Query =
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
        assert!(link.function::<Query>(0)(link.0, &FILE, &mut persist) >= 0);
        let persist = Com(persist);
        type Load = unsafe extern "system" fn(*mut c_void, *const u16, u32) -> HRESULT;
        let code = persist.function::<Load>(5)(persist.0, wide(file).as_ptr(), 0);
        assert!(code >= 0, "load: {code:x}");
        // without a window, a search, tracking or a change of the file
        type Resolve = unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> HRESULT;
        let code = link.function::<Resolve>(19)(link.0, null_mut(), 0x1 | 0x8 | 0x10 | 0x20);
        assert!(code >= 0, "resolve: {code:x}");
        type Path =
            unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> HRESULT;
        assert_eq!(
            link.function::<Path>(3)(link.0, text.as_mut_ptr(), 1024, null_mut(), 0),
            0
        );
        let target = shown(&text);
        assert_eq!(link.function::<Text>(6)(link.0, text.as_mut_ptr(), 1024), 0);
        let about = shown(&text);
        assert_eq!(link.function::<Text>(8)(link.0, text.as_mut_ptr(), 1024), 0);
        let folder = shown(&text);
        type Icon = unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut i32) -> HRESULT;
        let mut index = -1;
        assert_eq!(
            link.function::<Icon>(16)(link.0, text.as_mut_ptr(), 1024, &mut index),
            0
        );
        assert_eq!(index, 0);
        let icon = shown(&text);
        type Items = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
        let mut items = null_mut();
        let made = link.function::<Items>(4)(link.0, &mut items) == 0 && !items.is_null();
        CoTaskMemFree(items);
        ([target, about, folder, icon], made)
    }
}

/// Real files in temporary folders and the registry in memory.
#[test]
fn a_users_installation_on_the_disk_has_a_shortcut_that_windows_reads() {
    let temp = crate::disk::tests::Temp::new("Zoë shell");
    let root = &temp.0;
    let open = |name: &str| {
        std::fs::create_dir(root.join(name)).unwrap();
        crate::disk::Disk::open(&root.join(name)).unwrap()
    };
    let (mut programs, mut menu) = (open("programs"), open("menu"));
    let folders = Folders {
        programs: programs.shown().unwrap(),
        menu: menu.shown().unwrap(),
        desktop: String::new(),
    };
    let mut registry = FakeRegistry::default();
    let mut user = User {
        folders: folders.clone(),
        programs: &mut programs,
        menu: &mut menu,
        desktop: None,
        registry: &mut registry,
        own: None,
    };
    user.install(&package("1.2.0.2")).unwrap();
    user.upgrade(&package("1.2.0.4")).unwrap();
    let file = root.join("menu").join(LINK);
    let before = std::fs::read(&file).unwrap();

    // SAFETY: paired below, on this thread; the interfaces are gone by then.
    assert!(unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) } >= 0);
    let (found, items) = read(file.to_str().unwrap());
    // SAFETY: as above.
    unsafe { CoUninitialize() };
    let after = std::fs::read(&file).unwrap();
    user.rollback().unwrap();
    let kept = user.uninstall().unwrap().kept;
    let left = [user.programs.list("").unwrap(), user.menu.list("").unwrap()].concat();

    let [target, about, folder, icon] = found;
    assert_eq!(target, folders.current(PROGRAM));
    assert_eq!(
        (about.as_str(), folder.as_str()),
        ("A terminal with tabs", "%USERPROFILE%")
    );
    assert_eq!(icon, folders.current(ICON));
    assert!(items && before == after);
    assert_eq!((kept, left), (vec![], Vec::<String>::new()));
    assert!(registry.keys.is_empty());
}
