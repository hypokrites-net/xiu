//! The icon of the running window, for the taskbar and the task switcher. winit sets none under Wayland: there a
//! desktop finds the icon by the window's application id.

use winit::window::Window;

#[allow(dead_code, reason = "the files with the icon are not made here")]
#[path = "../../../xiu-package/src/icon.rs"]
mod icon;

/// The sizes of the small and the large icon of a window at this scale of its screen, as Windows counts them.
#[cfg(any(windows, test))]
fn sizes(scale: f64) -> [u32; 2] {
    [16.0, 32.0].map(|side| (side * scale).round() as u32)
}

/// Gives the window its icon, drawn for the scale of its screen.
#[cfg(windows)]
pub fn show(window: &Window, scale: f64) {
    use winit::platform::windows::WindowExtWindows;
    use winit::window::Icon;

    let [small, large] = sizes(scale).map(|size| {
        Icon::from_rgba(icon::pixels(size), size, size)
            .inspect_err(|e| log::warn!("no window icon of {size} pixels: {e}"))
            .ok()
    });
    window.set_window_icon(small);
    window.set_taskbar_icon(large);
}

/// Gives a window of X11 its icon. It has every size at once, and the desktop takes the one it needs.
#[cfg(target_os = "linux")]
pub fn show(window: &Window, _: f64) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(RawWindowHandle::Xlib(handle)) = window.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    if let Err(e) = put(handle.window as u32) {
        log::warn!("no window icon: {e}");
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn show(_: &Window, _: f64) {}

#[cfg(target_os = "linux")]
fn put(window: u32) -> Result<(), Box<dyn std::error::Error>> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    let (connection, _) = x11rb::connect(None)?;
    let name = connection.intern_atom(false, b"_NET_WM_ICON")?.reply()?;
    let kind = AtomEnum::CARDINAL;
    connection
        .change_property32(PropMode::REPLACE, window, name.atom, kind, &property())?
        .check()?;
    Ok(())
}

/// `_NET_WM_ICON`: for each size the width, the height and the pixels as ARGB.
#[cfg(any(target_os = "linux", test))]
fn property() -> Vec<u32> {
    let image = |size: u32| {
        let pixels = icon::pixels(size);
        let colours = pixels.as_chunks::<4>().0.iter();
        let colours: Vec<u32> = colours
            .map(|&[r, g, b, a]| u32::from_be_bytes([a, r, g, b]))
            .collect();
        [vec![size; 2], colours].concat()
    };
    [16, 24, 32, 48, 64, 128]
        .into_iter()
        .flat_map(image)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_gets_the_icon_at_the_scale_of_the_screen() {
        for (scale, sides) in [
            (1.0, [16, 32]),
            (1.25, [20, 40]),
            (1.5, [24, 48]),
            (1.75, [28, 56]),
            (3.0, [48, 96]),
        ] {
            assert_eq!(sizes(scale), sides);
        }
    }

    #[test]
    fn a_desktop_of_x11_gets_every_size_one_after_the_other() {
        let mut rest = property().into_iter();
        for size in [16, 24, 32, 48, 64, 128] {
            assert_eq!((rest.next(), rest.next()), (Some(size), Some(size)));
            let drawn = icon::pixels(size);
            for pixel in drawn.as_chunks::<4>().0 {
                let found = rest.next().unwrap();
                let parts = [16, 8, 0, 24].map(|bits| (found >> bits) as u8);
                assert_eq!(parts, *pixel);
            }
        }
        assert_eq!(rest.next(), None);
    }
}
