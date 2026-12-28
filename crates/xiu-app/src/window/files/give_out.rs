//! Files of this computer in the hands of Windows, which drags them to other programs.
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
use windows_sys::Win32::UI::Shell::{
    BHID_DataObject, ILCreateFromPathW, ILFree, SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, WindowFromPoint,
};
use windows_sys::core::{GUID, HRESULT, IUnknown_Vtbl};

const DATA_OBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);

/// One reference to an object of Windows.
pub(super) struct Object(*mut c_void);

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: a living object whose one reference this is.
        unsafe {
            let table = *self.0.cast::<*const IUnknown_Vtbl>();
            ((*table).Release)(self.0);
        }
    }
}

/// The first methods of a list of things of the shell.
#[repr(C)]
struct ArrayTable {
    base: IUnknown_Vtbl,
    bind: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
}

struct Ids(Vec<*mut ITEMIDLIST>);

impl Drop for Ids {
    fn drop(&mut self) {
        for id in &self.0 {
            // SAFETY: each came from `ILCreateFromPathW` and goes once.
            unsafe { ILFree(*id) };
        }
    }
}

/// The path as the shell takes it. None for one that it would take for another.
fn plain(path: &Path) -> Option<Vec<u16>> {
    let text = path.to_str()?;
    let text = text.strip_prefix(r"\\?\").unwrap_or(text);
    let steps = |step: &str| step.ends_with(['.', ' ']);
    let odd = text.len() > 240 || text.contains(['*', '?']) || text.split('\\').any(steps);
    (!odd).then(|| text.encode_utf16().chain([0]).collect())
}

/// These files as other programs take them. All of them, or none.
pub(super) fn object(paths: &[PathBuf]) -> Option<Object> {
    let mut ids = Ids(Vec::new());
    for path in paths {
        let path = plain(path)?;
        // SAFETY: the path ends in a zero.
        let id = unsafe { ILCreateFromPathW(path.as_ptr()) };
        if id.is_null() {
            return None;
        }
        ids.0.push(id);
    }
    let count = u32::try_from(ids.0.len()).ok().filter(|n| *n > 0)?;
    let mut array = null_mut();
    // SAFETY: so many living lists, and a place for the pointer.
    let made =
        unsafe { SHCreateShellItemArrayFromIDLists(count, ids.0.as_ptr().cast(), &mut array) };
    if made < 0 || array.is_null() {
        return None;
    }
    let array = Object(array);
    let mut data = null_mut();
    // SAFETY: the object is such a list, whose table begins so.
    let bound = unsafe {
        let table = *array.0.cast::<*const ArrayTable>();
        ((*table).bind)(
            array.0,
            null_mut(),
            &BHID_DataObject,
            &DATA_OBJECT,
            &mut data,
        )
    };
    (bound >= 0 && !data.is_null()).then(|| Object(data))
}

/// Drags until the button is let go. Whether it could begin.
pub(super) fn drag(window: HWND, paths: &[PathBuf]) -> bool {
    let Some(object) = object(paths) else {
        return false;
    };
    let mut effect = 0;
    let all = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
    // SAFETY: a window of this thread and a living object. Without a source Windows takes its own.
    unsafe { SHDoDragDrop(window, object.0, null_mut(), all, &mut effect) >= 0 }
}

fn mouse() -> Option<POINT> {
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: writes to the point.
    (unsafe { GetCursorPos(&mut at) } != 0).then_some(at)
}

/// Where the mouse is on the screen.
pub(super) fn mouse_at() -> Option<(f64, f64)> {
    mouse().map(|at| (f64::from(at.x), f64::from(at.y)))
}

/// Whether the mouse is over something that is not this window.
pub(super) fn elsewhere(window: HWND) -> bool {
    // SAFETY: a point, and what Windows itself says is there.
    mouse().is_some_and(|at| unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) != window })
}

/// `Ctrl`, `Shift` and `Alt` as they are held now. While another program drags, the window hears of no key.
pub(super) fn keys() -> [bool; 3] {
    // SAFETY: takes a number.
    [VK_CONTROL, VK_SHIFT, VK_MENU].map(|key| unsafe { GetAsyncKeyState(i32::from(key)) } < 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests::Folder;
    use windows_sys::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL};
    use windows_sys::Win32::System::Ole::{
        CF_HDROP, OleInitialize, OleUninitialize, ReleaseStgMedium,
    };
    use windows_sys::Win32::UI::Shell::DragQueryFileW;

    #[repr(C)]
    struct DataTable {
        base: IUnknown_Vtbl,
        get: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    }

    /// The names that another program reads from it.
    fn read(object: &Object) -> Vec<PathBuf> {
        let format = FORMATETC {
            cfFormat: CF_HDROP,
            ptd: null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
        };
        // SAFETY: the object is one of data, whose table begins so, and what it gives is let go once.
        unsafe {
            let mut medium: STGMEDIUM = std::mem::zeroed();
            let table = *object.0.cast::<*const DataTable>();
            assert_eq!(((*table).get)(object.0, &format, &mut medium), 0);
            let drop = medium.u.hGlobal.cast();
            let count = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
            let names = (0..count).map(|at| {
                let mut name = [0; 300];
                let length = DragQueryFileW(drop, at, name.as_mut_ptr(), 300);
                PathBuf::from(String::from_utf16(&name[..length as usize]).unwrap())
            });
            let names = names.collect();
            ReleaseStgMedium(&mut medium);
            names
        }
    }

    #[test]
    fn other_programs_get_the_very_files_or_none() {
        let folder = Folder::new();
        let root = std::fs::canonicalize(&folder.0).unwrap();
        std::fs::create_dir(root.join("inner")).unwrap();
        let paths = [root.join("a b.txt"), root.join("inner").join("c.txt")];
        for path in &paths {
            std::fs::write(path, "x").unwrap();
        }
        // SAFETY: this thread takes it and gives it back after the objects have gone.
        assert!(unsafe { OleInitialize(std::ptr::null()) } >= 0);
        let given = read(&object(&paths).unwrap());
        let given: Vec<_> = given
            .iter()
            .map(|path| std::fs::canonicalize(path).unwrap())
            .collect();
        assert_eq!(given, paths);
        // One that is not there, or that the shell would take for another, holds back all.
        std::fs::write(root.join("dot."), "x").unwrap();
        for odd in ["none.txt", "dot."] {
            assert!(object(&[paths[0].clone(), root.join(odd)]).is_none());
        }
        assert!(object(&[]).is_none());
        // SAFETY: the pair of the call above.
        unsafe { OleUninitialize() };
        std::fs::remove_file(root.join("dot.")).unwrap();
    }
}
