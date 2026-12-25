//! The connected monitors' work areas, in physical pixels. On Windows each monitor's work area
//! comes from GetMonitorInfoW (its rectangle less the taskbar and docked bars); elsewhere it is the
//! monitor's whole rectangle, which is all that winit gives.

use winit::event_loop::ActiveEventLoop;
use winit::monitor::MonitorHandle;
use xiu_core::{Rect, WorkArea};

pub fn work_areas(event_loop: &ActiveEventLoop) -> Vec<WorkArea> {
    event_loop
        .available_monitors()
        .filter_map(|m| work_area(&m))
        .collect()
}

#[cfg(windows)]
pub fn work_area(monitor: &MonitorHandle) -> Option<WorkArea> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    use winit::platform::windows::MonitorHandleExtWindows;

    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    // SAFETY: the handle is winit's for a connected monitor; `info` is sized for MONITORINFO.
    let ok = unsafe { GetMonitorInfoW(monitor.hmonitor() as _, &mut info) };
    if ok == 0 {
        return whole_monitor(monitor);
    }
    let r = info.rcWork;
    Some(WorkArea {
        rect: Rect::new(
            r.left,
            r.top,
            (r.right - r.left).max(0) as u32,
            (r.bottom - r.top).max(0) as u32,
        ),
        scale: monitor.scale_factor(),
    })
}

#[cfg(not(windows))]
pub fn work_area(monitor: &MonitorHandle) -> Option<WorkArea> {
    whole_monitor(monitor)
}

fn whole_monitor(monitor: &MonitorHandle) -> Option<WorkArea> {
    let pos = monitor.position();
    let size = monitor.size();
    (size.width > 0 && size.height > 0).then(|| WorkArea {
        rect: Rect::new(pos.x, pos.y, size.width, size.height),
        scale: monitor.scale_factor(),
    })
}

/// Logs whether the process is per-monitor DPI aware v2 (winit makes it so before the first
/// window; a manifest is not needed).
#[cfg(windows)]
pub fn log_dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::{
        AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        GetThreadDpiAwarenessContext,
    };
    // SAFETY: both calls only read the calling thread's DPI awareness context.
    let v2 = unsafe {
        AreDpiAwarenessContextsEqual(
            GetThreadDpiAwarenessContext(),
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    if v2 != 0 {
        log::info!("DPI awareness: per monitor v2");
    } else {
        log::warn!("DPI awareness is not per monitor v2");
    }
}

#[cfg(not(windows))]
pub fn log_dpi_awareness() {}
