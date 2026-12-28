//! What the window asks of the OS beyond winit: the OS's frame at a monitor's DPI, keeping the
//! window off the screen while it is shown to the OS (Windows' DWM cloak), and what a double click
//! is. Elsewhere the first two are not there: the frame is scaled from the one measured,
//! and the window stays hidden instead; a double click is Windows' default.

use winit::window::Window;
use xiu_core::Frame;
use xiu_core::controls::DoubleClick;

#[cfg(any(target_os = "linux", test))]
mod desktop_settings;
#[cfg(target_os = "linux")]
pub(crate) use desktop_settings::Monitor;
pub(crate) mod graphics;
pub(crate) mod window_icon;

#[cfg(target_os = "linux")]
pub mod linux {
    use winit::platform::{
        wayland::{EventLoopBuilderExtWayland, WindowAttributesExtWayland},
        x11::{EventLoopBuilderExtX11, WindowAttributesExtX11},
    };
    use winit::{
        event_loop::EventLoop,
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
        window::{Window, WindowAttributes},
    };
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ChangeWindowAttributesAux, ConnectionExt},
    };
    use xiu_core::linux::{self, APP_ID, Backend};

    fn loadable(name: &std::ffi::CStr) -> bool {
        // SAFETY: fixed NUL-terminated sonames. No symbols escape the probe.
        unsafe {
            let handle = libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if handle.is_null() {
                return false;
            }
            libc::dlclose(handle);
        }
        true
    }

    pub fn event_loop<T: 'static>() -> Result<EventLoop<T>, String> {
        let set = |key: &str| std::env::var(key).is_ok_and(|v| !v.is_empty());
        linux::build_display(
            linux::requested(std::env::var(linux::WINDOW_ENV).ok().as_deref()),
            set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET"),
            set("DISPLAY"),
            loadable,
            |backend| {
                let mut builder = EventLoop::<T>::with_user_event();
                match backend {
                    Some(Backend::Wayland) => {
                        builder.with_wayland();
                    }
                    Some(Backend::X11) => {
                        builder.with_x11();
                    }
                    None => {}
                }
                builder.build().map_err(|e| e.to_string())
            },
            |message| log::warn!("{message}"),
        )
    }

    pub fn identify(attrs: WindowAttributes, backend: Backend) -> WindowAttributes {
        match backend {
            Backend::Wayland => WindowAttributesExtWayland::with_name(attrs, APP_ID, APP_ID),
            Backend::X11 => WindowAttributesExtX11::with_name(attrs, APP_ID, APP_ID),
        }
    }

    /// Whether an X window has alpha is read from the window itself: it was made with it, or it
    /// never gets it. Whether anything composes the windows is known by who owns the selection
    /// that a compositing manager takes.
    pub fn glass_host(window: &Window) -> xiu_render::Host {
        use xiu_render::Host;
        let id = match window.window_handle().map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Xlib(handle)) => handle.window as u32,
            Ok(RawWindowHandle::Xcb(handle)) => handle.window.get(),
            Ok(RawWindowHandle::Wayland(_)) => return Host::Wayland,
            _ => return Host::Other,
        };
        let asked = || {
            let (conn, screen) = x11rb::connect(None).ok()?;
            let depth = conn.get_geometry(id).ok()?.reply().ok()?.depth;
            let name = format!("_NET_WM_CM_S{screen}");
            let manager = conn.intern_atom(false, name.as_bytes()).ok()?;
            let manager = manager.reply().ok()?.atom;
            let owner = conn.get_selection_owner(manager).ok()?.reply().ok()?.owner;
            Some((depth == 32, owner != x11rb::NONE))
        };
        let (alpha, composited) = asked().unwrap_or_default();
        Host::X11 { alpha, composited }
    }

    pub fn x11_work_area(window: &Window) -> Option<linux::X11Areas> {
        let RawWindowHandle::Xlib(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        let (conn, screen) = x11rb::connect(None).ok()?;
        let screen = conn.setup().roots.get(screen)?;
        let root = screen.root;
        // A map/expose may discard an unmapped drawable's contents. Keep the
        // server background black until the next present in that case.
        let attrs = ChangeWindowAttributesAux::new().background_pixel(0);
        if let Ok(cookie) = conn.change_window_attributes(handle.window as u32, &attrs) {
            let _ = cookie.check();
        }
        let property = |name: &[u8], offset, len| {
            let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
            if atom == 0 {
                return None;
            }
            let reply = conn
                .get_property(false, root, atom, AtomEnum::CARDINAL, offset, len)
                .ok()?
                .reply()
                .ok()?;
            Some(reply.value32()?.collect::<Vec<_>>())
        };
        let desktop = property(b"_NET_CURRENT_DESKTOP", 0, 1)
            .and_then(|v| v.first().copied())
            .unwrap_or(0);
        let gtk = property(format!("_GTK_WORKAREAS_D{desktop}").as_bytes(), 0, u32::MAX)
            .unwrap_or_default()
            .as_chunks::<4>()
            .0
            .iter()
            .filter_map(|area| linux::desktop_rect(area))
            .collect();
        let desktop = desktop
            .checked_mul(4)
            .and_then(|offset| property(b"_NET_WORKAREA", offset, 4))
            .and_then(|values| linux::desktop_rect(&values));
        Some(linux::X11Areas {
            root: xiu_core::Rect::new(
                0,
                0,
                screen.width_in_pixels.into(),
                screen.height_in_pixels.into(),
            ),
            gtk,
            desktop,
        })
    }
}

/// The identity of the foreground job. A lost or newly readable snapshot is a
/// change too. Tests supply a sequence of identities without touching a process.
pub(crate) trait ForegroundProbe {
    fn sample(&self, session: &xiu_pty::session::Session) -> Option<Vec<u32>>;
}

pub(crate) struct SystemForeground;

#[cfg(any(target_os = "linux", test))]
fn foreground_group(read: impl FnOnce() -> std::io::Result<Vec<u8>>) -> Option<Vec<u32>> {
    let stat = xiu_pty::procs::stat_of(&read().ok()?)?;
    u32::try_from(stat.tpgid)
        .ok()
        .filter(|&id| id > 0)
        .map(|id| vec![id])
}

impl ForegroundProbe for SystemForeground {
    #[cfg(target_os = "linux")]
    fn sample(&self, session: &xiu_pty::session::Session) -> Option<Vec<u32>> {
        let pid = session.pid();
        foreground_group(|| std::fs::read(format!("/proc/{pid}/stat")))
    }

    #[cfg(windows)]
    fn sample(&self, session: &xiu_pty::session::Session) -> Option<Vec<u32>> {
        let mut ids: Vec<_> = session.running()?.into_iter().map(|p| p.pid).collect();
        ids.sort_unstable();
        ids.dedup();
        Some(ids)
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    fn sample(&self, _: &xiu_pty::session::Session) -> Option<Vec<u32>> {
        None
    }
}

pub(crate) fn bell_attention(window: &Window) {
    window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct VisualPreferences {
    pub high_contrast: bool,
    pub reduced_motion: bool,
    /// The system's transparency effects are switched off: every window is solid.
    pub effects_off: bool,
}

/// Publish all flags together so a frame never mixes two desktop snapshots.
#[derive(Clone, Default)]
pub(crate) struct VisualSettings(std::sync::Arc<std::sync::atomic::AtomicU8>);

impl VisualSettings {
    pub fn visual_preferences(&self) -> VisualPreferences {
        let bits = self.0.load(std::sync::atomic::Ordering::Relaxed);
        VisualPreferences {
            high_contrast: bits & 1 != 0,
            reduced_motion: bits & 2 != 0,
            effects_off: bits & 4 != 0,
        }
    }

    #[cfg(any(windows, target_os = "linux", test))]
    fn replace(&self, value: VisualPreferences) -> bool {
        let bits = u8::from(value.high_contrast)
            | (u8::from(value.reduced_motion) << 1)
            | (u8::from(value.effects_off) << 2);
        self.0.swap(bits, std::sync::atomic::Ordering::Relaxed) != bits
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn publish<P>(&self, value: VisualPreferences, events: &xiu_core::wake::WakeSender<P>) {
        if self.replace(value) {
            events.send(xiu_core::wake::UserEvent::Wake);
        }
    }
}

#[cfg(windows)]
fn windows_preferences() -> VisualPreferences {
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
    };

    let mut contrast = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let mut animation: windows_sys::core::BOOL = 1;
    // SAFETY: each getter receives the correct initialized output type and size.
    let (has_contrast, has_animation) = unsafe {
        (
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                (&mut contrast as *mut HIGHCONTRASTW).cast(),
                0,
            ) != 0,
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut animation as *mut windows_sys::core::BOOL).cast(),
                0,
            ) != 0,
        )
    };
    VisualPreferences {
        high_contrast: has_contrast && contrast.dwFlags & HCF_HIGHCONTRASTON != 0,
        reduced_motion: has_animation && animation == 0,
        effects_off: transparency_effects() == Some(0),
    }
}

/// The switch "Transparency effects" of the settings of Windows, none where it was never kept.
#[cfg(windows)]
fn transparency_effects() -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows_sys::w;

    let mut value = 0_u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: both names end in NUL, and the value is read into four bytes of that size.
    let failed = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    (failed == 0).then_some(value)
}

/// Where the window is, as far as it decides whether it can be see-through.
#[cfg(windows)]
pub fn glass_host(_window: &Window) -> xiu_render::Host {
    xiu_render::Host::Windows
}

#[cfg(target_os = "linux")]
pub fn glass_host(window: &Window) -> xiu_render::Host {
    linux::glass_host(window)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn glass_host(_window: &Window) -> xiu_render::Host {
    xiu_render::Host::Other
}

/// Whether the system can blur what is behind this window. Windows' own backdrop is an attribute
/// of a window from Windows 11 22H2 on; an older one does not know it.
#[cfg(windows)]
pub fn can_blur(window: &Window) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_SYSTEMBACKDROP_TYPE, DwmGetWindowAttribute};
    let Some(hwnd) = hwnd(window) else {
        return false;
    };
    let mut kind = 0_i32;
    // SAFETY: `hwnd` is this window's; the attribute's value is four bytes, written into `kind`.
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            (&mut kind as *mut i32).cast(),
            std::mem::size_of::<i32>() as u32,
        )
    };
    result >= 0
}

#[cfg(not(windows))]
pub fn can_blur(_window: &Window) -> bool {
    false
}

/// Tells the system how to compose the window: by its alpha or as a solid one, and with what is
/// behind it blurred or as it is. A window that was never told is a solid one.
#[cfg(windows)]
pub fn set_glass(window: &Window, see_through: bool, blur: bool) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
        DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmEnableBlurBehindWindow,
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject};
    use windows_sys::Win32::UI::Controls::MARGINS;

    let Some(hwnd) = hwnd(window) else {
        return;
    };
    let set = |attribute: i32, value: i32| {
        // SAFETY: `hwnd` is this window's; each attribute's value is four bytes.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attribute as u32,
                (&value as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            )
        }
    };
    // SAFETY: the empty region is made and deleted here, and the structures are only read.
    let (alpha, frame) = unsafe {
        // The old call blurs nothing any more. With an empty region it has the window composed
        // by its alpha.
        let region = CreateRectRgn(0, 0, -1, -1);
        let behind = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
            fEnable: see_through.into(),
            hRgnBlur: region,
            fTransitionOnMaximized: 0,
        };
        let alpha = DwmEnableBlurBehindWindow(hwnd, &behind);
        DeleteObject(region);
        // The backdrop is drawn where the frame is: under the whole window, or nowhere.
        let edge = if see_through && blur { -1 } else { 0 };
        let margins = MARGINS {
            cxLeftWidth: edge,
            cxRightWidth: edge,
            cyTopHeight: edge,
            cyBottomHeight: edge,
        };
        (alpha, DwmExtendFrameIntoClientArea(hwnd, &margins))
    };
    let blurred = if see_through && blur {
        // Xiu's text is light on dark, so the backdrop is the dark one.
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
        set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW)
    } else {
        set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE)
    };
    log::info!(
        "see-through {see_through}, blur {blur}: the window (0x{alpha:08x}), its frame \
         (0x{frame:08x}), its backdrop (0x{blurred:08x})"
    );
}

/// On Wayland the window stops saying that it hides what is behind it. An X window is composed
/// by its alpha if it was made with one. Neither has a blur here.
#[cfg(not(windows))]
pub fn set_glass(window: &Window, see_through: bool, _blur: bool) {
    log::info!("see-through {see_through}");
    window.set_transparent(see_through);
}

#[cfg(test)]
#[test]
fn a_desktop_s_flags_are_published_together_and_only_when_they_change() {
    let settings = VisualSettings::default();
    for bits in 0..8 {
        let value = VisualPreferences {
            high_contrast: bits & 1 != 0,
            reduced_motion: bits & 2 != 0,
            effects_off: bits & 4 != 0,
        };
        assert_eq!(settings.replace(value), bits != 0, "{value:?}");
        assert!(!settings.replace(value));
        assert_eq!(settings.visual_preferences(), value);
    }
}

#[cfg(test)]
#[test]
fn the_linux_probe_reads_the_foreground_group_from_the_shell_stat() {
    let read = || Ok(b"71 (name with ) here) S 12 71 71 7 89".to_vec());
    assert_eq!(foreground_group(read), Some(vec![89]));
    assert_eq!(
        foreground_group(|| Ok(b"71 (sh) S 12 71 71 7 -1".to_vec())),
        None
    );
    assert_eq!(
        foreground_group(|| Err(std::io::ErrorKind::NotFound.into())),
        None
    );
}

#[cfg(windows)]
pub(crate) fn hwnd(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as windows_sys::Win32::Foundation::HWND),
        _ => None,
    }
}

/// The frame (outer less inner size) this window has at `scale`, as Windows computes it for its
/// styles at that DPI (AdjustWindowRectExForDpi). `None` when it cannot be asked.
#[cfg(windows)]
pub fn frame_at(window: &Window, scale: f64) -> Option<Frame> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GWL_STYLE, GetWindowLongW};

    let hwnd = hwnd(window)?;
    // SAFETY: `hwnd` is this window's, alive while `window` is.
    let (style, ex_style) = unsafe {
        (
            GetWindowLongW(hwnd, GWL_STYLE) as u32,
            GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
        )
    };
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let dpi = xiu_core::geometry::dpi_of(scale);
    // SAFETY: `rect` is valid for reads and writes of a RECT.
    let ok = unsafe { AdjustWindowRectExForDpi(&mut rect, style, 0, ex_style, dpi) };
    (ok != 0).then(|| Frame {
        w: (rect.right - rect.left).max(0) as u32,
        h: (rect.bottom - rect.top).max(0) as u32,
    })
}

#[cfg(not(windows))]
pub fn frame_at(_window: &Window, _scale: f64) -> Option<Frame> {
    None
}

/// Cloaks the window (shown to the OS, not drawn on the screen) or uncloaks it. Whether it worked.
#[cfg(windows)]
pub fn set_cloaked(window: &Window, cloaked: bool) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};

    let Some(hwnd) = hwnd(window) else {
        return false;
    };
    let value: i32 = cloaked.into();
    // SAFETY: `hwnd` is this window's; the attribute's value is a BOOL, four bytes.
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK as u32,
            (&value as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        )
    };
    if result < 0 {
        log::warn!(
            "the window could not be {}cloaked (0x{result:08x})",
            if cloaked { "" } else { "un" }
        );
    }
    result >= 0
}

#[cfg(not(windows))]
pub fn set_cloaked(_window: &Window, _cloaked: bool) -> bool {
    false
}

/// Whether the window is maximised now, as the OS has it. On Windows winit's own flag follows
/// WM_SIZE, which comes after the move to the maximised place (WM_WINDOWPOSCHANGED, winit's
/// Moved): read then, it would take the maximised rectangle for a normal place. IsZoomed reads
/// the window's style, set before it moves.
#[cfg(windows)]
pub fn is_maximised(window: &Window) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed;
    match hwnd(window) {
        // SAFETY: `hwnd` is this window's, alive while `window` is.
        Some(hwnd) => unsafe { IsZoomed(hwnd) != 0 },
        None => window.is_maximized(),
    }
}

#[cfg(not(windows))]
pub fn is_maximised(window: &Window) -> bool {
    window.is_maximized()
}

/// The CPU time this process has used so far, in user and kernel mode, all its threads (for
/// `--bench`): GetProcessTimes.
#[cfg(windows)]
pub fn process_cpu_time() -> Option<std::time::Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let zero = || FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero(), zero(), zero(), zero());
    // SAFETY: the current process's pseudo handle, and four FILETIMEs valid for writes.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    // FILETIMEs count 100 ns
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Some(std::time::Duration::from_nanos(
        (ticks(kernel) + ticks(user)) * 100,
    ))
}

/// Not asked elsewhere yet: a bench there gives frame times only.
#[cfg(not(windows))]
pub fn process_cpu_time() -> Option<std::time::Duration> {
    None
}

/// What a double click is on this computer (the top strip): Windows' own setting
/// (GetDoubleClickTime, and SM_CXDOUBLECLK and SM_CYDOUBLECLK at 96 DPI, logical pixels); Xiu's
/// defaults for what cannot be read (`DoubleClick::from_os`).
#[cfg(windows)]
pub fn double_click() -> DoubleClick {
    use windows_sys::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SM_CXDOUBLECLK, SM_CYDOUBLECLK};

    // SAFETY: each reads a system setting and takes no pointer.
    let (ms, width, height) = unsafe {
        (
            GetDoubleClickTime(),
            GetSystemMetricsForDpi(SM_CXDOUBLECLK, 96),
            GetSystemMetricsForDpi(SM_CYDOUBLECLK, 96),
        )
    };
    DoubleClick::from_os(ms, width, height)
}

/// Xiu's defaults elsewhere (Windows' own).
#[cfg(not(windows))]
pub fn double_click() -> DoubleClick {
    DoubleClick::default()
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum EndMsg {
    Allow,
    Finish,
    Ignore,
    Forward,
}

#[cfg(any(windows, test))]
fn end_session_message(msg: u32, wparam: usize) -> EndMsg {
    match (msg, wparam) {
        (0x11, _) => EndMsg::Allow, // WM_QUERYENDSESSION never interrupts or vetoes
        (0x16, 0) => EndMsg::Ignore,
        (0x16, _) => EndMsg::Finish, // WM_ENDSESSION, after every query was accepted
        _ => EndMsg::Forward,
    }
}

#[cfg(windows)]
pub(crate) use subclass::EndSubclass;

#[cfg(windows)]
mod subclass {
    use super::{EndMsg, end_session_message, hwnd};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_SETTINGCHANGE, WM_SYSCOLORCHANGE};
    use winit::window::Window;

    // Each instance owns a window on this UI thread. The callback never borrows
    // the application handler, including if a message nests during placement IO.
    struct Hook {
        end: Rc<dyn Fn()>,
        visuals: super::VisualSettings,
    }
    thread_local! { static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) }; }

    unsafe extern "system" fn procedure(
        window: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        if matches!(msg, WM_SETTINGCHANGE | WM_SYSCOLORCHANGE) {
            if let Some(settings) = HOOK.with_borrow(|h| h.as_ref().map(|h| h.visuals.clone())) {
                settings.replace(super::windows_preferences());
            }
            // SAFETY: Windows supplied this live window handle; a null rect invalidates it all.
            unsafe { InvalidateRect(window, std::ptr::null(), 0) };
        }
        match end_session_message(msg, wparam) {
            EndMsg::Allow => 1,
            EndMsg::Ignore => 0,
            EndMsg::Finish => {
                if let Some(hook) = HOOK.with_borrow(|h| h.as_ref().map(|h| h.end.clone())) {
                    hook();
                }
                0
            }
            // SAFETY: unhandled messages must pass down the window's subclass chain.
            EndMsg::Forward => unsafe { DefSubclassProc(window, msg, wparam, lparam) },
        }
    }

    pub(crate) struct EndSubclass(Arc<Window>);
    impl EndSubclass {
        pub(crate) fn install(
            window: &Arc<Window>,
            visuals: super::VisualSettings,
            hook: impl Fn() + 'static,
        ) -> std::io::Result<Self> {
            visuals.replace(super::windows_preferences());
            let handle = hwnd(window).ok_or(std::io::ErrorKind::NotFound)?;
            // SAFETY: installed and removed on the window's thread. The hook owns
            // its state; Windows receives no borrowed Rust pointers.
            if unsafe { SetWindowSubclass(handle, Some(procedure), 1, 0) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            HOOK.with(|h| {
                h.replace(Some(Hook {
                    end: Rc::new(hook),
                    visuals,
                }))
            });
            Ok(Self(window.clone()))
        }
    }

    impl Drop for EndSubclass {
        fn drop(&mut self) {
            if let Some(window) = hwnd(&self.0) {
                // SAFETY: this guard still owns the window and uses the install's id/procedure.
                unsafe { RemoveWindowSubclass(window, Some(procedure), 1) };
            }
            HOOK.with(|h| h.replace(None));
        }
    }
}

#[cfg(any(test, unix))]
fn pipe_to_wake(mut reader: impl std::io::Read, send: impl FnOnce(xiu_core::wake::UserEvent)) {
    let mut byte = [0];
    loop {
        match reader.read(&mut byte) {
            Ok(1) if byte == [1] => return send(xiu_core::wake::UserEvent::EndSession),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            _ => return,
        }
    }
}

#[cfg(unix)]
pub(crate) mod sigterm {
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, RawFd};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use xiu_core::wake::WakeSender;

    // An already-dispatched handler may run during teardown. Keep the two
    // endpoints valid until process exit: a recycled fd must never be written.
    static PIPE: OnceLock<(File, File)> = OnceLock::new();
    static WRITE: AtomicI32 = AtomicI32::new(-1);
    static RECEIVED: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_term(_: libc::c_int) {
        RECEIVED.store(true, Ordering::Release);
        // SAFETY: the fd is retained for process lifetime; write end is nonblocking.
        unsafe { libc::write(WRITE.load(Ordering::Relaxed), [1_u8].as_ptr().cast(), 1) };
    }

    fn pipe() -> io::Result<(File, File)> {
        let mut fds: [RawFd; 2] = [-1; 2];
        #[cfg(target_os = "linux")]
        // SAFETY: room for both descriptors.
        let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
        #[cfg(not(target_os = "linux"))]
        // SAFETY: platforms without pipe2 must set CLOEXEC separately.
        let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: ownership of both newly created descriptors transfers once.
        let pair = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
        #[cfg(not(target_os = "linux"))]
        for fd in fds {
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        // Only the signal handler writes; a full pipe already has a wake pending.
        if unsafe { libc::fcntl(fds[1], libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(pair)
    }

    pub(crate) struct Bridge {
        old: libc::sigaction,
        worker: Option<std::thread::JoinHandle<()>>,
    }

    pub(crate) fn install<P: Send + Sync + 'static>(wakes: WakeSender<P>) -> io::Result<Bridge> {
        if PIPE.get().is_none() {
            let pair = pipe()?;
            let _ = PIPE.set(pair);
        }
        let (reader, writer) = PIPE.get().unwrap();
        WRITE.store(writer.as_raw_fd(), Ordering::Relaxed);
        RECEIVED.store(false, Ordering::Relaxed);
        // SAFETY: initialise the entire struct including its otherwise unused fields.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = on_term as extern "C" fn(libc::c_int) as libc::sighandler_t;
        unsafe { libc::sigemptyset(&mut action.sa_mask) };
        let mut old = std::mem::MaybeUninit::uninit();
        if unsafe { libc::sigaction(libc::SIGTERM, &action, old.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful sigaction wrote the previous handler.
        let mut bridge = Bridge {
            old: unsafe { old.assume_init() },
            worker: None,
        };
        bridge.worker = Some(
            std::thread::Builder::new()
                .name("xiu-signals".into())
                .spawn(move || {
                    super::pipe_to_wake(reader, |event| {
                        if RECEIVED.load(Ordering::Acquire) {
                            wakes.send(event);
                        }
                    });
                })?,
        );
        Ok(bridge)
    }

    impl Drop for Bridge {
        fn drop(&mut self) {
            // SAFETY: restore exactly the previous action, with no changes to the
            // signal mask. Wake a reader that would otherwise outlive the loop.
            unsafe { libc::sigaction(libc::SIGTERM, &self.old, std::ptr::null_mut()) };
            if let Some(worker) = self.worker.take() {
                unsafe { libc::write(WRITE.load(Ordering::Relaxed), [0_u8].as_ptr().cast(), 1) };
                let _ = worker.join();
            }
        }
    }
}

#[cfg(test)]
#[test]
fn query_always_allows_only_a_committed_end_runs_the_planner() {
    use EndMsg::*;
    for (msg, w, expected) in [
        (0x11, 0, Allow),
        (0x11, 1, Allow),
        (0x16, 0, Ignore),
        (0x16, 1, Finish),
        (0x10, 1, Forward),
    ] {
        assert_eq!(end_session_message(msg, w), expected);
    }
}

#[cfg(test)]
#[test]
fn pipe_bytes_wake_the_event_loop_without_installing_a_signal_handler() {
    use std::io::Write;
    for byte in [0, 1] {
        let (read, mut write) = std::io::pipe().unwrap();
        write.write_all(&[byte]).unwrap();
        let mut got = None;
        pipe_to_wake(read, |event| got = Some(event));
        assert_eq!(
            got,
            (byte == 1).then_some(xiu_core::wake::UserEvent::EndSession)
        );
    }
}

#[cfg(all(test, windows))]
mod tests {
    use windows_sys::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SM_CXDOUBLECLK, SM_CYDOUBLECLK};

    /// The double click on the top strip is this computer's: its time, and its rectangle's width
    /// and height each from its own setting (read here the same way, at 96 DPI).
    #[test]
    fn a_double_click_is_windows_own_setting() {
        let d = super::double_click();
        // SAFETY: each reads a system setting and takes no pointer.
        let (ms, cx, cy) = unsafe {
            (
                GetDoubleClickTime(),
                GetSystemMetricsForDpi(SM_CXDOUBLECLK, 96),
                GetSystemMetricsForDpi(SM_CYDOUBLECLK, 96),
            )
        };
        assert!(ms > 0 && cx > 0 && cy > 0, "{ms} {cx} {cy}");
        assert_eq!(
            (d.ms, d.px, d.py),
            (f64::from(ms), f64::from(cx), f64::from(cy))
        );
    }
}
