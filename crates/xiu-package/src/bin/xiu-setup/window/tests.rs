//! The real window, never shown, over a made-up installation: its controls are pressed by Windows' own messages.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use xiu_package::setup::{Found, Look};

use super::*;

#[derive(Default)]
struct MadeUp {
    runs: AtomicBool,
    asked: Mutex<Vec<(Step, Wants)>>,
    started: AtomicBool,
}

impl House for MadeUp {
    fn act(&self, step: Step, wants: Wants) -> Report {
        self.asked.lock().unwrap().push((step, wants));
        let (end, line) = if self.runs.load(Ordering::SeqCst) {
            (End::Running, "versions/liminal-xiu.exe: in use")
        } else {
            (End::Done, "1.2.0 is installed.")
        };
        Report {
            end,
            lines: vec![line.into()],
        }
    }
    fn start(&self) -> Result<(), String> {
        self.started.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn dialog(found: Found) -> Dialog {
    let look = Look {
        found,
        folder: r"C:\Users\Zoë B\AppData\Local\Programs\liminal-xiu".into(),
        wants: Wants {
            desktop: Some(false),
            path: Some(true),
        },
        remains: false,
    };
    Dialog::new("1.2.0".into(), look, false)
}

fn text(control: HWND) -> String {
    let mut room = vec![0u16; 2048];
    // SAFETY: the buffer is as long as said.
    let length = unsafe { GetWindowTextW(control, room.as_mut_ptr(), room.len() as i32) };
    String::from_utf16(&room[..length as usize]).unwrap()
}

/// Handles messages until something is so, or fails after ten seconds.
fn until(window: HWND, so: impl Fn() -> bool) {
    let start = Instant::now();
    while !so() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "nothing happened"
        );
        // SAFETY: a message that lives through the calls.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                pass(window, &message);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn click(control: HWND) {
    // SAFETY: a control of this thread's window.
    unsafe { SendMessageW(control, BM_CLICK, 0, 0) };
}

/// A click by somebody who has seen the page.
fn click_later(control: HWND) {
    // SAFETY: a number is asked for.
    let double = unsafe { GetDoubleClickTime() };
    std::thread::sleep(Duration::from_millis(u64::from(double) + 50));
    click(control);
}

fn parts() -> Parts {
    state(|s| s.parts).unwrap()
}

/// Whether the control has the style of a visible one, though the window is not shown.
fn is_there(control: HWND) -> bool {
    // SAFETY: a control of this thread's window.
    unsafe { GetWindowLongW(control, GWL_STYLE) as u32 & WS_VISIBLE != 0 }
}

#[test]
fn the_window_asks_waits_installs_and_starts() {
    let house = Arc::new(MadeUp::default());
    house.runs.store(true, Ordering::SeqCst);
    let window = open(dialog(Found::Nothing), house.clone()).unwrap();
    let parts = parts();
    assert_eq!(text(window), "Liminal Xiu Setup");
    assert_eq!(text(parts.heading), "Liminal Xiu 1.2.0");
    assert!(text(parts.text).contains(r"Zoë B\AppData"));
    assert_eq!(parts.boxes.map(is_there), [true, true]);
    assert_eq!(parts.buttons.map(is_there), [true, true, false]);
    assert_eq!(text(parts.buttons[0]), "&Install");
    // SAFETY: a control of this window, a message without pointers.
    let ticked = |i: usize| unsafe { SendMessageW(parts.boxes[i], BM_GETCHECK, 0, 0) };
    assert_eq!([ticked(0), ticked(1)], [0, 1]);
    click(parts.boxes[0]);
    click(parts.boxes[1]);
    assert_eq!([ticked(0), ticked(1)], [1, 0]);

    click_later(parts.buttons[0]);
    until(window, || text(parts.heading) == "Xiu is running");
    assert!(text(parts.text).contains("in use"));
    assert_eq!(parts.boxes.map(is_there), [false, false]);
    assert_eq!(text(parts.buttons[0]), "Cancel");
    house.runs.store(false, Ordering::SeqCst);
    // the window's own clock asks again
    until(window, || text(parts.text) == "1.2.0 is installed.");
    let wants = Wants {
        desktop: Some(true),
        path: Some(false),
    };
    let asked = house.asked.lock().unwrap().clone();
    assert!(asked.len() >= 2 && asked.iter().all(|a| *a == (Step::Install, wants)));
    assert_eq!(text(parts.buttons[0]), "&Start");
    click_later(parts.buttons[0]);
    assert!(house.started.load(Ordering::SeqCst));
    // SAFETY: a number is asked about.
    assert_eq!(unsafe { IsWindow(window) }, 0);
    assert_eq!(leave(), End::Done);
}

#[test]
fn enter_keeps_a_newer_version_and_escape_leaves() {
    let house = Arc::new(MadeUp::default());
    let window = open(dialog(Found::Newer("1.4.0".into())), house.clone()).unwrap();
    let parts = parts();
    click_later(parts.buttons[0]);
    // the second half of a double click does not answer the question
    click(parts.buttons[0]);
    assert_eq!(text(parts.heading), "Replace 1.4.0 by the older 1.2.0?");
    // SAFETY: messages without pointers, to the window of this thread.
    let first = unsafe { SendMessageW(window, DM_GETDEFID, 0, 0) };
    assert_eq!(first >> 16, HAS_DEFAULT);
    assert_eq!((first & 0xffff) as usize, BUTTONS + 1);
    assert_eq!(text(parts.buttons[1]), "Cancel");
    // SAFETY: as above.
    unsafe { SendMessageW(window, WM_COMMAND, ESCAPE, 0) };
    assert_eq!(leave(), End::Cancelled);
    assert!(house.asked.lock().unwrap().is_empty());
}

/// Writes the pages as pictures into the folder XIU_SETUP_PICTURES, to look at them: outside of the screen, the
/// window is drawn and nobody sees it.
#[test]
#[ignore = "writes pictures for a person to look at"]
fn pictures_of_the_pages() {
    use windows_sys::Win32::Graphics::Gdi::*;
    let folder = std::env::var("XIU_SETUP_PICTURES").unwrap();
    let running = Arc::new(MadeUp::default());
    running.runs.store(true, Ordering::SeqCst);
    let done = Arc::new(MadeUp::default());
    for (name, found, presses, house) in [
        ("install", Found::Nothing, 0, &done),
        ("installed", Found::Nothing, 1, &done),
        ("running", Found::Nothing, 1, &running),
        ("upgrade", Found::Older("1.1.0b".into()), 0, &done),
        ("same", Found::Same, 0, &done),
        ("newer", Found::Newer("1.4.0".into()), 0, &done),
        ("question", Found::Newer("1.4.0".into()), 1, &done),
    ] {
        let window = open(dialog(found), Arc::clone(house) as Arc<dyn House>).unwrap();
        let parts = parts();
        if presses == 1 {
            let before = text(parts.heading) + &text(parts.text);
            click_later(parts.buttons[0]);
            until(window, || {
                let now = text(parts.heading) + &text(parts.text);
                now != before && !now.contains("Installing")
            });
        }
        // SAFETY: handles are made and given back here, and the buffer has room for the rows that are read.
        unsafe {
            SetWindowPos(
                window,
                null_mut(),
                -20000,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let mut place: RECT = std::mem::zeroed();
            GetWindowRect(window, &mut place);
            let (width, height) = (place.right - place.left, place.bottom - place.top);
            let screen = GetDC(null_mut());
            let memory = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let old = SelectObject(memory, bitmap);
            windows_sys::Win32::Storage::Xps::PrintWindow(window, memory, 0);
            SelectObject(memory, old);
            let mut about: BITMAPINFO = std::mem::zeroed();
            about.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..about.bmiHeader
            };
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                pixels.as_mut_ptr().cast(),
                &mut about,
                DIB_RGB_COLORS,
            );
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(null_mut(), screen);
            for pixel in pixels.chunks_mut(4) {
                pixel.swap(0, 2);
                pixel[3] = 255;
            }
            let file = std::fs::File::create(format!("{folder}/{name}.png")).unwrap();
            let mut encoder = png::Encoder::new(file, width as u32, height as u32);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&pixels).unwrap();
            DestroyWindow(window);
        }
        leave();
    }
}

/// Every control lies inside the window, and none on another.
#[test]
fn nothing_overlaps_on_any_page() {
    for found in [
        Found::Nothing,
        Found::Older("1.1.0b".into()),
        Found::Same,
        Found::Newer("1.4.0".into()),
    ] {
        let window = open(dialog(found.clone()), Arc::new(MadeUp::default())).unwrap();
        let parts = parts();
        let place = |control: HWND| {
            // SAFETY: a rectangle that lives through the call.
            unsafe {
                let mut place: RECT = std::mem::zeroed();
                GetWindowRect(control, &mut place);
                place
            }
        };
        let all = [parts.heading, parts.text]
            .into_iter()
            .chain(parts.boxes)
            .chain(parts.buttons);
        let there: Vec<RECT> = all.filter(|c| is_there(*c)).map(place).collect();
        let whole = place(window);
        for (i, a) in there.iter().enumerate() {
            assert!(a.left > whole.left && a.right < whole.right && a.bottom < whole.bottom);
            assert!(a.right > a.left && a.bottom > a.top);
            for b in &there[i + 1..] {
                let apart = a.right <= b.left
                    || b.right <= a.left
                    || a.bottom <= b.top
                    || b.bottom <= a.top;
                assert!(apart, "{found:?} {i}");
            }
        }
        // SAFETY: the window of this thread.
        unsafe { DestroyWindow(window) };
        leave();
    }
}
