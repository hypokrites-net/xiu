//! The scroll bar of a page that is taller than the window.
use super::*;

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Whether this point of the window is on the bar, which lies over the page.
    pub(super) fn on_bar(&self, at: (f64, f64)) -> bool {
        self.html_ready()
            && self.pointer.layout().zone(at.0, at.1) == controls::Zone::Content
            && self
                .of_bar(at)
                .is_some_and(|(bar, [x, y], height)| bar.takes(x) && (0. ..height).contains(&y))
    }

    /// The bar, the point from the upper left corner of the page's part of the window, and how high that is.
    fn of_bar(&self, (x, y): (f64, f64)) -> Option<(Bar, [f32; 2], f32)> {
        let page = self.html.source.as_ref()?.lock().ok()?;
        let view = page.viewport();
        let top = f64::from(self.page_room().0);
        let at = [x, y - top].map(|v| v as f32 / view.device_pixel_ratio);
        Some((page.bar()?, at, view.height))
    }

    pub(super) fn let_go_of_bar(&mut self) {
        if self.html.bar.take().is_some() {
            self.show_held_bar(false);
        }
    }

    fn show_held_bar(&mut self, held: bool) {
        if let Some(mut page) = self.html.source.as_ref().and_then(|s| s.lock().ok()) {
            page.hold_bar(held);
        }
        self.html_redraw();
    }

    /// Whether the event is for the bar. The page then hears nothing of it.
    pub(super) fn bar_pointer(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let Some(grab) = self.html.bar else {
                    return false;
                };
                let at = (position.x, position.y);
                let ready = self.html_ready();
                let Some((bar, [_, y], _)) = self.of_bar(at).filter(|_| ready) else {
                    self.let_go_of_bar();
                    return true;
                };
                self.html_send(Command::Drag((y - grab) * bar.ratio));
            }
            WindowEvent::MouseInput { button, state, .. } if state.is_pressed() => {
                if self.html.bar.is_some() {
                    return true;
                }
                let Some(at) = self.widget_pointer.point.filter(|&at| self.on_bar(at)) else {
                    return false;
                };
                let Some((bar, [_, y], _)) = self.of_bar(at) else {
                    return false;
                };
                if *button != MouseButton::Left || self.html.mouse.is_some() {
                    return true;
                }
                let thumb = bar.thumb;
                if y < thumb.y {
                    self.html_send(Command::Scroll(Motion::PageUp));
                } else if y >= thumb.y + thumb.height {
                    self.html_send(Command::Scroll(Motion::PageDown));
                } else {
                    self.html.bar = Some(y - thumb.y);
                    self.show_held_bar(true);
                }
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                ..
            } if self.html.bar.is_some() => self.let_go_of_bar(),
            _ => return false,
        }
        true
    }
}
