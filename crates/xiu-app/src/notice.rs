//! A native message box on Windows and a software-drawn Linux startup notice.

#[cfg(windows)]
pub fn error(caption: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
    };
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let (text, caption) = (wide(text), wide(caption));
    // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call; no owner window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

#[cfg(not(windows))]
pub fn error(caption: &str, text: &str) {
    eprintln!("{} {caption}: {text}", xiu_core::stamp::prefix("xiu")); // stamped, as the log's lines
}

// Independent of winit and the GPU. Even if the selected display failed,
// a second protocol (e.g. XWayland) may still be reachable.
#[cfg(target_os = "linux")]
pub use panel::Failure;

#[cfg(target_os = "linux")]
pub fn startup(reason: Failure, diagnostic: &str) {
    error(xiu_core::title::APP_TITLE, diagnostic);
    // Both protocols can block even during setup. Bound the whole attempt,
    // including fallback. The process exits on return, closing the display.
    let start = std::time::Instant::now();
    let (done, dismissed) = std::sync::mpsc::channel();
    match std::thread::Builder::new()
        .name("xiu-notice".into())
        .spawn(move || {
            show(reason);
            let _ = done.send(());
        }) {
        Ok(_) => {
            let _ = dismissed.recv_timeout(panel::remaining(start.elapsed()));
        }
        Err(e) => log::warn!("Cannot start notice: {e}"),
    }
}

#[cfg(target_os = "linux")]
fn show(reason: Failure) {
    use xiu_core::linux::{Backend, WINDOW_ENV, requested};
    let dots = panel::draw(reason);
    let result = match requested(std::env::var(WINDOW_ENV).ok().as_deref()) {
        Some(Backend::X11) => x11(&dots).or_else(|_| wayland::show(&dots)),
        _ => wayland::show(&dots).or_else(|_| x11(&dots)),
    };
    if let Err(e) = result {
        log::warn!("Cannot display startup notice: {e}");
    }
}

#[cfg(any(target_os = "linux", test))]
mod panel {
    use std::time::Duration;

    pub fn remaining(elapsed: Duration) -> Duration {
        Duration::from_secs(60).saturating_sub(elapsed)
    }

    #[derive(Default)]
    pub struct Panel {
        pub configured: bool,
        pub closed: bool,
    }

    impl Panel {
        pub fn awaiting_configure(&self) -> bool {
            !self.configured && !self.closed
        }

        pub fn input<T: PartialEq>(&mut self, state: T, pressed: T) {
            self.closed |= state == pressed;
        }
    }

    #[test]
    fn setup_and_both_displays_share_one_minute() {
        assert_eq!(remaining(Duration::ZERO), Duration::from_secs(60));
        assert_eq!(remaining(Duration::from_secs(59)), Duration::from_secs(1));
        assert_eq!(remaining(Duration::from_secs(61)), Duration::ZERO);
    }

    #[test]
    fn only_known_presses_dismiss_the_notice() {
        use winit::event::ElementState::{Pressed, Released};
        let mut panel = Panel::default();
        panel.input(Some(Released), Some(Pressed));
        assert!(panel.awaiting_configure());
        panel.configured = true;
        panel.input(None, Some(Pressed));
        assert!(!panel.awaiting_configure() && !panel.closed);
        panel.input(Some(Pressed), Some(Pressed));
        assert!(panel.closed);
        panel.input(Some(Released), Some(Pressed));
        assert!(panel.closed);
    }

    pub const W: u16 = 440;
    pub const H: u16 = 148;
    #[derive(Clone, Copy)]
    pub enum Failure {
        Display,
        Adapter,
        Frame,
        /// Drawing stopped later on, and could not be started again.
        Drawing,
        /// Xiu itself failed.
        Fault,
    }

    impl Failure {
        fn text(self) -> &'static str {
            match self {
                Self::Display => "CANNOT OPEN DISPLAY",
                Self::Adapter => "NO USABLE GPU ADAPTER",
                Self::Frame => "CANNOT DRAW FIRST FRAME",
                Self::Drawing => "CANNOT DRAW ANY LONGER",
                Self::Fault => "ENDED BY A FAULT IN XIU",
            }
        }
    }

    // A tiny built-in alphabet keeps this last resort independent of the
    // font configuration. Each column has its top pixel in bit zero.
    const LETTERS: [[u8; 5]; 26] = [
        [126, 9, 9, 9, 126],
        [127, 73, 73, 73, 54],
        [62, 65, 65, 65, 34],
        [127, 65, 65, 34, 28],
        [127, 73, 73, 73, 65],
        [127, 9, 9, 9, 1],
        [62, 65, 73, 73, 122],
        [127, 8, 8, 8, 127],
        [65, 65, 127, 65, 65],
        [32, 64, 64, 64, 63],
        [127, 8, 20, 34, 65],
        [127, 64, 64, 64, 64],
        [127, 2, 12, 2, 127],
        [127, 4, 8, 16, 127],
        [62, 65, 65, 65, 62],
        [127, 9, 9, 9, 6],
        [62, 65, 81, 33, 94],
        [127, 9, 25, 41, 70],
        [38, 73, 73, 73, 50],
        [1, 1, 127, 1, 1],
        [63, 64, 64, 64, 63],
        [31, 32, 64, 32, 31],
        [127, 32, 24, 32, 127],
        [99, 20, 8, 20, 99],
        [3, 4, 120, 4, 3],
        [97, 81, 73, 69, 67],
    ];
    pub type Dot = (u16, u16, u16);
    pub fn draw(reason: Failure) -> Vec<Dot> {
        let mut dots = Vec::new();
        for (text, y, size) in [
            ("LIMINAL XIU", 22, 2),
            (reason.text(), 60, 3),
            ("CLICK TO CLOSE", 112, 2),
        ] {
            let left = (W - text.len() as u16 * 6 * size) / 2;
            for (i, letter) in text.bytes().enumerate() {
                if letter == b' ' {
                    continue;
                }
                for (col, bits) in LETTERS[usize::from(letter - b'A')].iter().enumerate() {
                    for row in 0..7 {
                        if bits & (1 << row) != 0 {
                            dots.push((left + (i * 6 + col) as u16 * size, y + row * size, size));
                        }
                    }
                }
            }
        }
        dots
    }
    #[test]
    fn notices_name_the_failure_and_fit_the_surface() {
        for (reason, word) in [
            (Failure::Display, "DISPLAY"),
            (Failure::Adapter, "GPU ADAPTER"),
            (Failure::Frame, "FIRST FRAME"),
            (Failure::Drawing, "ANY LONGER"),
            (Failure::Fault, "FAULT"),
        ] {
            assert!(reason.text().contains(word));
            let dots = draw(reason);
            assert!(dots.iter().any(|&(_, y, s)| y == 60 && s == 3));
            assert!(dots.iter().all(|&(x, y, s)| x + s <= W && y + s <= H));
        }
        assert_ne!(draw(Failure::Display), draw(Failure::Adapter));
    }
}

#[cfg(target_os = "linux")]
type Result = std::result::Result<(), Box<dyn std::error::Error>>;

#[cfg(target_os = "linux")]
fn x11(dots: &[panel::Dot]) -> Result {
    use x11rb::{
        connection::Connection,
        protocol::{Event, xproto::*},
        wrapper::ConnectionExt as _,
    };
    use xiu_core::linux::APP_ID;
    let (conn, n) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[n];
    let id = conn.generate_id()?;
    let gc = conn.generate_id()?;
    let attrs = CreateWindowAux::new()
        .background_pixel(screen.black_pixel)
        .event_mask(
            EventMask::EXPOSURE
                | EventMask::BUTTON_PRESS
                | EventMask::KEY_PRESS
                | EventMask::STRUCTURE_NOTIFY,
        );
    conn.create_window(
        screen.root_depth,
        id,
        screen.root,
        0,
        0,
        panel::W,
        panel::H,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &attrs,
    )?
    .check()?;
    conn.change_property8(
        PropMode::REPLACE,
        id,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        b"Liminal Xiu",
    )?;
    conn.change_property8(
        PropMode::REPLACE,
        id,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        format!("{APP_ID}\0{APP_ID}\0").as_bytes(),
    )?;
    let protocols = conn.intern_atom(false, b"WM_PROTOCOLS")?.reply()?.atom;
    let close = conn.intern_atom(false, b"WM_DELETE_WINDOW")?.reply()?.atom;
    conn.change_property32(PropMode::REPLACE, id, protocols, AtomEnum::ATOM, &[close])?;
    conn.create_gc(gc, id, &CreateGCAux::new().foreground(screen.white_pixel))?;
    let rects: Vec<_> = dots
        .iter()
        .map(|&(x, y, s)| Rectangle {
            x: x as i16,
            y: y as i16,
            width: s,
            height: s,
        })
        .collect();
    conn.map_window(id)?;
    conn.flush()?;
    loop {
        match conn.wait_for_event()? {
            Event::Expose(_) => {
                conn.poly_fill_rectangle(id, gc, &rects)?;
                conn.flush()?;
            }
            Event::ButtonPress(_) | Event::KeyPress(_) | Event::DestroyNotify(_) => break,
            Event::ClientMessage(e) if e.type_ == protocols && e.data.as_data32()[0] == close => {
                break;
            }
            Event::Error(e) => return Err(format!("{e:?}").into()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod wayland {
    use super::panel::{Dot, H, Panel, W};
    use rustix::fs::{MemfdFlags, memfd_create};
    use std::{fs::File, io::Write, os::fd::AsFd};
    use wayland_client::{
        Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
            wl_shm_pool, wl_surface,
        },
    };
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

    pub fn show(dots: &[Dot]) -> super::Result {
        let conn = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<Panel>(&conn)?;
        let q = &queue.handle();
        let compositor: wl_compositor::WlCompositor = globals.bind(q, 1..=1, ())?;
        let shell: xdg_wm_base::XdgWmBase = globals.bind(q, 1..=1, ())?;
        let shm: wl_shm::WlShm = globals.bind(q, 1..=1, ())?;
        let _seat: wl_seat::WlSeat = globals.bind(q, 1..=1, ())?;
        let surface = compositor.create_surface(q, ());
        let role = shell.get_xdg_surface(&surface, q, ());
        let top = role.get_toplevel(q, ());
        top.set_app_id(xiu_core::linux::APP_ID.into());
        top.set_title(xiu_core::title::APP_TITLE.into());
        top.set_min_size(W.into(), H.into());
        top.set_max_size(W.into(), H.into());
        surface.commit();

        let mut pixels = vec![0u8; usize::from(W) * usize::from(H) * 4];
        for &(x, y, s) in dots {
            for row in y..y + s {
                let start = (usize::from(row) * usize::from(W) + usize::from(x)) * 4;
                pixels[start..start + usize::from(s) * 4].fill(255);
            }
        }
        let mut file = File::from(memfd_create("xiu-notice", MemfdFlags::CLOEXEC)?);
        file.write_all(&pixels)?;
        let pool = shm.create_pool(file.as_fd(), pixels.len() as i32, q, ());
        let buffer = pool.create_buffer(
            0,
            W.into(),
            H.into(),
            i32::from(W) * 4,
            wl_shm::Format::Xrgb8888,
            q,
            (),
        );
        let mut panel = Panel::default();
        while panel.awaiting_configure() {
            queue.blocking_dispatch(&mut panel)?;
        }
        if !panel.closed {
            surface.attach(Some(&buffer), 0, 0);
            surface.damage(0, 0, W.into(), H.into());
            surface.commit();
            while !panel.closed {
                queue.blocking_dispatch(&mut panel)?;
            }
        }
        Ok(())
    }
    delegate_noop!(Panel:ignore wl_compositor::WlCompositor);
    delegate_noop!(Panel:ignore wl_shm::WlShm);
    delegate_noop!(Panel:ignore wl_shm_pool::WlShmPool);
    delegate_noop!(Panel:ignore wl_surface::WlSurface);
    delegate_noop!(Panel:ignore wl_buffer::WlBuffer);

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Panel {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Panel {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            e: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping { serial } = e {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Panel {
        fn event(
            p: &mut Self,
            s: &xdg_surface::XdgSurface,
            e: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure { serial } = e {
                s.ack_configure(serial);
                p.configured = true;
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Panel {
        fn event(
            p: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            e: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            p.closed |= matches!(e, xdg_toplevel::Event::Close);
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for Panel {
        fn event(
            _: &mut Self,
            s: &wl_seat::WlSeat,
            e: wl_seat::Event,
            _: &(),
            _: &Connection,
            q: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(c),
            } = e
            {
                if c.contains(wl_seat::Capability::Pointer) {
                    s.get_pointer(q, ());
                }
                if c.contains(wl_seat::Capability::Keyboard) {
                    s.get_keyboard(q, ());
                }
            }
        }
    }
    impl Dispatch<wl_pointer::WlPointer, ()> for Panel {
        fn event(
            p: &mut Self,
            _: &wl_pointer::WlPointer,
            e: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_pointer::Event::Button { state, .. } = e {
                p.input(state, WEnum::Value(wl_pointer::ButtonState::Pressed));
            }
        }
    }
    impl Dispatch<wl_keyboard::WlKeyboard, ()> for Panel {
        fn event(
            p: &mut Self,
            _: &wl_keyboard::WlKeyboard,
            e: wl_keyboard::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_keyboard::Event::Key { state, .. } = e {
                p.input(state, WEnum::Value(wl_keyboard::KeyState::Pressed));
            }
        }
    }
}
