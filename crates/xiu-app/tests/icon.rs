//! The icon of a built program, read as Explorer and the taskbar read it. The tests of xiu-cli run this file too.
#![cfg(windows)]

use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;

use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[allow(dead_code, reason = "only the pixels are held against the program's")]
#[path = "../../xiu-package/src/icon.rs"]
mod icon;

/// The first icon of a file at this size, as RGBA.
fn first_icon(file: &std::path::Path, size: u32) -> Option<Vec<u8>> {
    let mut name: Vec<u16> = file.as_os_str().encode_wide().collect();
    name.push(0);
    let side = size as i32;
    let mut handle = null_mut();
    // SAFETY: the name ends with a zero, there is room for one handle and for the rows that are read, and all handles
    // are given back.
    unsafe {
        if PrivateExtractIconsW(name.as_ptr(), 0, side, side, &mut handle, null_mut(), 1, 0) != 1 {
            return None;
        }
        let mut parts: ICONINFO = std::mem::zeroed();
        assert_ne!(GetIconInfo(handle, &mut parts), 0);
        let mut about: BITMAPINFO = std::mem::zeroed();
        about.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side,
            // from the top down
            biHeight: -side,
            biPlanes: 1,
            biBitCount: 32,
            ..about.bmiHeader
        };
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        let screen = GetDC(null_mut());
        let room = pixels.as_mut_ptr().cast();
        let rows = GetDIBits(
            screen,
            parts.hbmColor,
            0,
            size,
            room,
            &mut about,
            DIB_RGB_COLORS,
        );
        ReleaseDC(null_mut(), screen);
        DeleteObject(parts.hbmColor);
        DeleteObject(parts.hbmMask);
        DestroyIcon(handle);
        assert_eq!(rows, side);
        for pixel in pixels.chunks_mut(4) {
            pixel.swap(0, 2);
        }
        Some(pixels)
    }
}

#[test]
fn the_program_has_the_icon_at_every_size() {
    let app = option_env!("CARGO_BIN_EXE_liminal-xiu");
    let program = app.or(option_env!("CARGO_BIN_EXE_xiu")).unwrap();
    for size in [16, 20, 24, 32, 40, 48, 64, 128, 256] {
        let found = first_icon(program.as_ref(), size);
        assert!(found == Some(icon::pixels(size)), "{program}: {size}");
    }
    // a program without one
    assert_eq!(first_icon(&std::env::current_exe().unwrap(), 16), None);
}
