//! The click that brings the window back to the front. A pop-up that stood open while another program had the focus
//! is as it was left: that click is for the window, and the next one for the pop-up.
use super::*;
use winit::event::{MouseButton, TouchPhase};
use xiu_core::controls::{Symbol, Zone};

/// How long after the focus came a press still belongs to the click that brought it. The systems tell the focus
/// just before the press or just after it.
const WITH_FOCUS_MS: f64 = 250.;
/// How long before the focus a press may have come and still be the one that brought it.
const BEFORE_FOCUS_MS: f64 = 1000.;

#[derive(Clone, Copy, PartialEq)]
enum Press {
    Button(MouseButton),
    Finger(u64),
}

/// Where the rest of a press goes.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// As ever.
    Usual,
    /// To the strip, the border and the buttons of the window alone.
    Window,
    Nowhere,
}

#[derive(Default)]
pub(super) struct Raise {
    /// When the focus came, until the first press after it.
    came: Option<f64>,
    /// The last press without the focus.
    pressed: Option<f64>,
    held: Vec<(Press, Way)>,
}

impl Raise {
    pub(super) fn focus_came(&mut self, now: f64) {
        let brought = self
            .pressed
            .take()
            .is_some_and(|at| now - at < BEFORE_FOCUS_MS);
        self.came = (!brought).then_some(now);
    }

    /// Whether the click that brought the window back is still held on a pop-up or beside it.
    pub(super) fn takes(&self) -> bool {
        self.held.iter().any(|(_, way)| *way == Way::Nowhere)
    }

    /// What is held now has lost its meaning for a pop-up.
    pub(super) fn focus_went(&mut self) {
        self.came = None;
        self.pressed = None;
        for (_, way) in &mut self.held {
            *way = Way::Window;
        }
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// The window has the focus, at `now` milliseconds of its clock.
    pub(super) fn focus_gained(&mut self, now: f64) {
        self.focused = true;
        self.raise.focus_came(now);
    }

    /// Whether something lies open that a click could close or change.
    pub(super) fn popup_open(&self) -> bool {
        self.surfaces.owner().is_some()
            || self.keyboard.page.active()
            || self.surfaces.address.is_some()
    }

    fn over_popup(&self, at: (f64, f64)) -> bool {
        let layout = self.widget_pointer.layout.as_ref();
        (self.surfaces.owner().is_some() && layout.is_some_and(|l| menu::spot(l, at).is_some()))
            || self.keyboard.page.lies_at(at)
    }

    /// A part of the click that brought the window back, or of one that was half done when the focus went. The
    /// buttons of the window, its strip and its border take it; an open pop-up does not.
    pub(super) fn raising(&mut self, event: &WindowEvent, now: f64) -> Option<Pointed> {
        let (press, begins, ends, at) = match event {
            WindowEvent::MouseInput { state, button, .. } => (
                Press::Button(*button),
                state.is_pressed(),
                !state.is_pressed(),
                self.widget_pointer.point,
            ),
            WindowEvent::Touch(t) => (
                Press::Finger(t.id),
                t.phase == TouchPhase::Started,
                matches!(t.phase, TouchPhase::Ended | TouchPhase::Cancelled),
                Some((t.location.x, t.location.y)),
            ),
            _ => return None,
        };
        if begins {
            self.raise.held.retain(|(p, _)| *p != press);
            let came = self.raise.came.take();
            if !self.focused {
                self.raise.pressed = Some(now);
            }
            let raises = !self.focused || came.is_some_and(|at| now - at < WITH_FOCUS_MS);
            let way = if !raises || !self.popup_open() {
                Way::Usual
            } else if at.is_some_and(|at| self.of_window(at)) {
                Way::Window
            } else {
                Way::Nowhere
            };
            self.raise.held.push((press, way));
        }
        let place = self.raise.held.iter().position(|(p, _)| *p == press)?;
        let (_, way) = self.raise.held[place];
        if ends {
            self.raise.held.swap_remove(place);
        }
        match way {
            Way::Usual => None,
            Way::Nowhere => Some(Pointed::Taken),
            Way::Window if !self.popup_open() => None,
            Way::Window => Some(Pointed::Window(
                pointer(&mut self.pointer, event, now).unwrap_or_default(),
            )),
        }
    }

    fn of_window(&self, at: (f64, f64)) -> bool {
        let zone = self.pointer.layout().zone(at.0, at.1);
        matches!(
            zone,
            Zone::Drag
                | Zone::Resize(_)
                | Zone::Symbol(Symbol::Triangle | Symbol::Square | Symbol::Cross)
        ) && !self.over_popup(at)
    }

    /// The wheel over the pop-ups of the window, which let nothing of it through. One that waits behind another
    /// program stays where it is.
    pub(super) fn popup_wheel(
        &mut self,
        event: &WindowEvent,
        grid: Option<xiu_core::scene::Grid>,
    ) -> bool {
        let WindowEvent::MouseWheel { delta, .. } = event else {
            return false;
        };
        let owned = self.surfaces.owner().is_some();
        if !owned && !self.keyboard.page.active() {
            return false;
        }
        if !self.focused {
            return true;
        }
        if owned {
            let rows = match delta {
                winit::event::MouseScrollDelta::LineDelta(_, y) => -f64::from(*y),
                winit::event::MouseScrollDelta::PixelDelta(p) => {
                    -p.y / (self.pointer.layout().scale * 24.)
                }
            };
            self.widget_pointer.wheel(&mut self.surfaces, rows);
        } else if let (Some(grid), Some(shell)) = (grid, &mut self.shell) {
            let now = self.started.elapsed().as_millis() as u64;
            self.keyboard
                .pointer(now, event, grid.cell, grid.margins, shell);
        }
        true
    }
}
