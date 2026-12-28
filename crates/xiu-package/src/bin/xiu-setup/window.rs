//! The setup's one window: Windows' own controls in its own font and colours. It shows the page that [`Dialog`]
//! describes, tells it what was pressed and does what it answers. Steps run on a thread of their own, so the window
//! never stands still.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, CreateFontIndirectW, DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK,
    DeleteObject, DrawTextW, GetDC, HFONT, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE,
    RDW_UPDATENOW, RedrawWindow, ReleaseDC, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
};
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use xiu_package::product;
use xiu_package::setup::dialog::{BOXES, Button, Dialog, Task, View};
use xiu_package::setup::{End, Report, Step};
use xiu_package::windows::Wants;

/// What the window works on: this account's Windows, or a made-up one in the tests.
pub trait House: Send + Sync {
    /// One step, on a thread of its own.
    fn act(&self, step: Step, wants: Wants) -> Report;
    fn start(&self) -> Result<(), String>;
}

/// A step has ended; its report is in the channel.
const REPORTED: u32 = WM_APP + 1;
/// The numbers of the controls: the buttons of a page from here on, and the boxes.
const BUTTONS: usize = 100;
const BOX: usize = 200;
/// Esc, as Windows' dialogs name it.
const ESCAPE: usize = IDCANCEL as usize;
const HAS_DEFAULT: isize = 0x534b;
// styles of the control "Static" (winuser.h)
const SS_ICON: u32 = 0x3;
const SS_NOPREFIX: u32 = 0x80;
const SS_EDITCONTROL: u32 = 0x2000;

const FRAME: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;

#[derive(Clone, Copy)]
struct Parts {
    window: HWND,
    icon: HWND,
    heading: HWND,
    text: HWND,
    boxes: [HWND; 2],
    buttons: [HWND; 3],
}

struct State {
    dialog: Dialog,
    house: Arc<dyn House>,
    parts: Parts,
    /// For the text and for the heading.
    fonts: [HFONT; 2],
    /// The page that is drawn.
    shown: Option<View>,
    /// When its buttons came.
    turned: Instant,
    reports: (Sender<Report>, Receiver<Report>),
}

thread_local! {
    /// Never borrowed while Windows is called: it calls back.
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn state<T>(run: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with_borrow_mut(|state| state.as_mut().map(run))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// One text in a small window of its own.
pub fn message(text: &str) {
    let (text, title) = (wide(text), wide(product::NAME));
    // SAFETY: both texts end with a zero and live through the call.
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        )
    };
}

/// Shows the window until it is closed.
pub fn run(dialog: Dialog, house: Arc<dyn House>) -> End {
    let Some(window) = open(dialog, house) else {
        message("Windows did not open the window of this setup. /quiet does without one.");
        return End::Failed;
    };
    // SAFETY: the window of this thread, and a message that lives through the calls.
    unsafe {
        ShowWindow(window, SW_SHOWNORMAL);
        SetForegroundWindow(window);
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            pass(window, &message);
        }
    }
    leave()
}

fn pass(window: HWND, message: &MSG) {
    // SAFETY: a message that was just received.
    unsafe {
        if IsDialogMessageW(window, message) == 0 {
            TranslateMessage(message);
            DispatchMessageW(message);
        }
    }
}

/// Gives the fonts back and says how it ended.
fn leave() -> End {
    let Some(state) = STATE.take() else {
        return End::Failed;
    };
    for font in state.fonts {
        // SAFETY: made in `fonts`, and the controls that had it are gone with the window.
        unsafe { DeleteObject(font) };
    }
    state.dialog.end()
}

/// Makes the window, hidden, with its first page.
fn open(dialog: Dialog, house: Arc<dyn House>) -> Option<HWND> {
    let class = wide("LiminalSetup");
    let title = wide(&format!("{} Setup", product::NAME));
    // SAFETY: every text ends with a zero and lives through its call; the class has a procedure of the right type.
    let parts = unsafe {
        // the controls of the manifest's version take part from here on
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        });
        let module = GetModuleHandleW(null());
        // number 1 is the icon that build.rs puts into the program
        let icon = LoadIconW(module, 1 as _);
        // a second one of the same name is refused, and the first one stays
        RegisterClassW(&WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(procedure),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as usize as _,
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
        });
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            FRAME,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if window.is_null() {
            return None;
        }
        let control = |class: &str, text: &str, style: u32, number: usize| {
            CreateWindowExW(
                0,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | style,
                0,
                0,
                0,
                0,
                window,
                number as _,
                module,
                null(),
            )
        };
        let words = SS_NOPREFIX | SS_EDITCONTROL | WS_VISIBLE;
        let tick = BS_AUTOCHECKBOX as u32 | WS_TABSTOP;
        let push = BS_PUSHBUTTON as u32 | WS_TABSTOP;
        let parts = Parts {
            window,
            icon: control("Static", "", SS_ICON | WS_VISIBLE, 0),
            heading: control("Static", "", words, 0),
            text: control("Static", "", words, 0),
            boxes: [0, 1].map(|i| control("Button", BOXES[i], tick, BOX + i)),
            buttons: [0, 1, 2].map(|i| control("Button", "", push, BUTTONS + i)),
        };
        SendMessageW(parts.icon, STM_SETICON, icon as usize, 0);
        SetTimer(window, 1, 1000, None);
        parts
    };
    STATE.set(Some(State {
        dialog,
        house,
        parts,
        fonts: [null_mut(); 2],
        shown: None,
        turned: Instant::now(),
        reports: channel(),
    }));
    let window = parts.window;
    // SAFETY: the window made above.
    set_fonts(unsafe { GetDpiForWindow(window) });
    show();
    centre(window);
    Some(window)
}

fn centre(window: HWND) {
    // SAFETY: plain numbers are asked for and set.
    unsafe {
        let (mut screen, mut own): (RECT, RECT) = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut screen).cast(), 0);
        GetWindowRect(window, &mut own);
        let middle = |from: i32, to: i32, size: i32| from + ((to - from - size) / 2).max(0);
        SetWindowPos(
            window,
            null_mut(),
            middle(screen.left, screen.right, own.right - own.left),
            middle(screen.top, screen.bottom, own.bottom - own.top),
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// The font of Windows' messages at this resolution, and a larger one for the heading.
fn set_fonts(dpi: u32) {
    // SAFETY: the structure has the size it says and lives through the call.
    let fonts = unsafe {
        let mut found: NONCLIENTMETRICSW = std::mem::zeroed();
        found.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            found.cbSize,
            (&raw mut found).cast(),
            0,
            dpi,
        );
        let mut large = found.lfMessageFont;
        large.lfHeight = large.lfHeight * 4 / 3;
        [found.lfMessageFont, large].map(|font| CreateFontIndirectW(&font))
    };
    let Some((parts, old)) = state(|s| (s.parts, std::mem::replace(&mut s.fonts, fonts))) else {
        return;
    };
    let small = [parts.text]
        .into_iter()
        .chain(parts.boxes)
        .chain(parts.buttons);
    // SAFETY: controls of this window; the old fonts are used no more.
    unsafe {
        SendMessageW(parts.heading, WM_SETFONT, fonts[1] as usize, 0);
        for control in small {
            SendMessageW(control, WM_SETFONT, fonts[0] as usize, 0);
        }
        for font in old.into_iter().filter(|f| !f.is_null()) {
            DeleteObject(font);
        }
    }
}

/// How wide and high a text is, broken at this width.
fn measure(window: HWND, font: HFONT, text: &str, width: i32) -> (i32, i32) {
    let text = wide(text);
    let mut room = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: 0,
    };
    // SAFETY: the text ends with a zero; what is taken is given back.
    unsafe {
        let screen = GetDC(window);
        let old = SelectObject(screen, font);
        DrawTextW(
            screen,
            text.as_ptr(),
            -1,
            &mut room,
            DT_CALCRECT | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX,
        );
        SelectObject(screen, old);
        ReleaseDC(window, screen);
    }
    (room.right, room.bottom)
}

/// Draws the page that the dialog is at, if it is another one than before.
fn show() {
    let Some((parts, fonts, view, before)) = state(|s| {
        let view = s.dialog.view();
        let before = s.shown.replace(view.clone());
        (s.parts, s.fonts, view, before)
    }) else {
        return;
    };
    if before.as_ref() == Some(&view) {
        return;
    }
    let window = parts.window;
    // SAFETY: controls of this window; every text ends with a zero and lives through its call.
    unsafe {
        let dpi = GetDpiForWindow(window) as i32;
        let size = |n: i32| (n * dpi + 48) / 96;
        let place = |control: HWND, x: i32, y: i32, width: i32, height: i32| {
            SetWindowPos(
                control,
                null_mut(),
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        };
        let (width, margin, left) = (size(460), size(20), size(68));
        let room = width - left - margin;
        let mut y = margin;
        place(parts.icon, margin, y, size(32), size(32));
        for (control, font, text) in [
            (parts.heading, fonts[1], &view.heading),
            (parts.text, fonts[0], &view.text),
        ] {
            let (_, height) = measure(window, font, text, room);
            SetWindowTextW(control, wide(text).as_ptr());
            place(control, left, y, room, height);
            y += height + size(12);
        }
        for (i, control) in parts.boxes.into_iter().enumerate() {
            let on = view.boxes.map(|b| b[i]);
            ShowWindow(control, if on.is_some() { SW_SHOWNA } else { SW_HIDE });
            if let Some(on) = on {
                SendMessageW(control, BM_SETCHECK, usize::from(on), 0);
                let (_, height) = measure(window, fonts[0], BOXES[i], room);
                place(control, left, y, room, height + size(4));
                y += height + size(10);
            }
        }
        y = (y + size(8)).max(size(130));
        let high = size(26);
        let mut right = width - margin;
        for (i, control) in parts.buttons.into_iter().enumerate().rev() {
            let Some(button) = view.buttons.get(i) else {
                ShowWindow(control, SW_HIDE);
                continue;
            };
            let label = button.label();
            let (wide_as, _) = measure(window, fonts[0], label, width);
            let wide_as = (wide_as + size(24)).max(size(84));
            right -= wide_as;
            SetWindowTextW(control, wide(label).as_ptr());
            let style = if i == view.first {
                BS_DEFPUSHBUTTON
            } else {
                BS_PUSHBUTTON
            };
            SendMessageW(control, BM_SETSTYLE, style as usize, 1);
            place(control, right, y, wide_as, high);
            ShowWindow(control, SW_SHOWNA);
            right -= size(8);
        }
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: y + high + margin,
        };
        AdjustWindowRectExForDpi(&mut frame, FRAME, 0, 0, dpi as u32);
        SetWindowPos(
            window,
            null_mut(),
            0,
            0,
            frame.right - frame.left,
            frame.bottom - frame.top,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        // the page as a whole, with the controls that did not change
        let all = RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW;
        RedrawWindow(window, null(), null_mut(), all);
        // a tick in a box moves nothing
        if before.is_none_or(|b| b.buttons != view.buttons || b.heading != view.heading) {
            state(|s| s.turned = Instant::now());
            let to = parts.buttons.get(view.first);
            SetFocus(match to {
                Some(button) if !view.buttons.is_empty() => *button,
                _ => window,
            });
        }
    }
}

/// Tells the dialog something and does what it answers.
fn tell(what: impl FnOnce(&mut Dialog) -> Task) {
    let Some((task, window)) = state(|s| (what(&mut s.dialog), s.parts.window)) else {
        return;
    };
    match task {
        Task::Nothing => {}
        Task::Act(step, wants) => act(step, wants),
        Task::Start | Task::Close => {
            if task == Task::Start
                && let Some(house) = state(|s| Arc::clone(&s.house))
                && let Err(why) = house.start()
            {
                message(&format!("{} did not start: {why}", product::SHORT));
            }
            // SAFETY: the window of this thread.
            unsafe { DestroyWindow(window) };
            return;
        }
    }
    show();
}

fn act(step: Step, wants: Wants) {
    let Some((house, sender, window)) = state(|s| {
        (
            Arc::clone(&s.house),
            s.reports.0.clone(),
            s.parts.window as isize,
        )
    }) else {
        return;
    };
    std::thread::spawn(move || {
        let run = std::panic::AssertUnwindSafe(|| house.act(step, wants));
        let report = std::panic::catch_unwind(run).unwrap_or_else(|_| Report {
            end: End::Failed,
            lines: vec!["A fault in this setup stopped it. Start it again.".into()],
        });
        if sender.send(report).is_ok() {
            // SAFETY: a number is posted; a window that is gone refuses it.
            unsafe { PostMessageW(window as HWND, REPORTED, 0, 0) };
        }
    });
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND if (wparam >> 16) as u32 == BN_CLICKED => {
            let number = wparam & 0xffff;
            if number == ESCAPE {
                tell(Dialog::close);
            } else if let Some(which) = number.checked_sub(BOX).filter(|n| *n < BOXES.len()) {
                // SAFETY: a control of this window.
                let on = unsafe { SendMessageW(lparam as HWND, BM_GETCHECK, 0, 0) } == 1;
                tell(|dialog| {
                    dialog.tick_box(which, on);
                    Task::Nothing
                });
            } else if let Some(button) = pressed(number) {
                tell(|dialog| dialog.press(button));
            } else if let Some(Some(first)) =
                state(|s| s.parts.buttons.get(s.shown.as_ref()?.first).copied())
            {
                // the click took the focus with it, and Enter would press that button
                // SAFETY: a control of this window.
                unsafe { SetFocus(first) };
            }
            0
        }
        // which button Enter presses: the one with the focus, else the page's first choice
        DM_GETDEFID => {
            // SAFETY: no pointer is passed.
            let focus = unsafe { GetFocus() };
            let number = state(|s| {
                let own = s.parts.buttons.iter().position(|b| *b == focus);
                own.or(s.shown.as_ref().map(|v| v.first)).unwrap_or(0)
            });
            HAS_DEFAULT << 16 | (BUTTONS + number.unwrap_or(0)) as isize
        }
        REPORTED => {
            if let Some(Ok(report)) = state(|s| s.reports.1.try_recv()) {
                tell(|dialog| dialog.report(report));
            }
            0
        }
        WM_TIMER => {
            tell(Dialog::tick);
            0
        }
        WM_CLOSE => {
            tell(Dialog::close);
            0
        }
        WM_DPICHANGED => {
            // SAFETY: Windows passes the place the window should have now.
            let to = unsafe { *(lparam as *const RECT) };
            set_fonts((wparam & 0xffff) as u32);
            state(|s| s.shown = None);
            // SAFETY: the window of this thread.
            unsafe {
                SetWindowPos(
                    window,
                    null_mut(),
                    to.left,
                    to.top,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            show();
            0
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's own loop.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: passed on as it came.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// The button with this number on the page that is drawn. The second half of a double click comes when the next page
/// may have another button in the same place: it is no answer to that page.
fn pressed(number: usize) -> Option<Button> {
    let which = number.checked_sub(BUTTONS)?;
    // SAFETY: a number is asked for.
    let double = Duration::from_millis(unsafe { GetDoubleClickTime() }.into());
    state(|s| {
        let view = s.shown.as_ref().filter(|_| s.turned.elapsed() > double)?;
        view.buttons.get(which).copied()
    })?
}

#[cfg(test)]
mod tests;
