//! What the graphics library reports without being asked. By itself it panics then, which would end the window with
//! all its tabs. Here the first error is kept until the window asks for it, and starts its renderer again.

use std::fmt;
use std::panic::Location;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How much of the library's words is kept, in characters.
pub const MAX_WORDS: usize = 500;

/// What kind of error the library reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsFault {
    /// There was no memory left for a texture or a buffer.
    OutOfMemory,
    /// Xiu called it in a way that it refuses.
    WrongCall,
    /// It failed in itself, or in the driver.
    Internal,
}

impl GraphicsFault {
    fn of(error: &wgpu::Error) -> Self {
        match error {
            wgpu::Error::OutOfMemory { .. } => Self::OutOfMemory,
            wgpu::Error::Validation { .. } => Self::WrongCall,
            wgpu::Error::Internal { .. } => Self::Internal,
        }
    }
}

/// An error that the graphics library reported without being asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphicsError {
    pub fault: GraphicsFault,
    /// The step of the renderer that was being done.
    pub place: &'static Location<'static>,
    /// The library's own words, about pipelines and sizes, in one line of at most [`MAX_WORDS`] characters.
    pub words: String,
}

impl fmt::Display for GraphicsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.fault {
            GraphicsFault::OutOfMemory => "out of graphics memory",
            GraphicsFault::WrongCall => "a wrong graphics call",
            GraphicsFault::Internal => "an error in the graphics library",
        };
        write!(f, "{what}: {}", self.words)
    }
}

/// `words` in one line, cut at [`MAX_WORDS`] characters.
pub fn cut(words: &str) -> String {
    let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(MAX_WORDS).collect()
}

struct Seen {
    first: Option<GraphicsError>,
    step: &'static Location<'static>,
}

/// The errors of one device. Every clone tells of the same ones.
#[derive(Clone)]
pub struct Errors(Arc<Mutex<Seen>>);

impl Default for Errors {
    #[track_caller]
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Seen {
            first: None,
            step: Location::caller(),
        })))
    }
}

impl Errors {
    /// Takes the errors that `device` reports from now on.
    #[track_caller]
    pub fn watch(device: &wgpu::Device) -> Self {
        let errors = Self::default();
        let told = errors.clone();
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            told.report(GraphicsFault::of(&error), &error.to_string());
        }));
        errors
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The renderer's next step begins at the caller's line.
    #[track_caller]
    pub(crate) fn step(&self) {
        self.seen().step = Location::caller();
    }

    /// Keeps an error if it is the first: those after it are mostly its echo.
    pub fn report(&self, fault: GraphicsFault, words: &str) {
        let mut seen = self.seen();
        if seen.first.is_none() {
            let error = GraphicsError {
                fault,
                place: seen.step,
                words: cut(words),
            };
            log::error!("{error} ({})", error.place);
            seen.first = Some(error);
        }
    }

    /// Whether there is an error that nobody took yet.
    pub fn any(&self) -> bool {
        self.seen().first.is_some()
    }

    pub fn take(&self) -> Option<GraphicsError> {
        self.seen().first.take()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// No device in tests runs out of memory, so the library's error is made here.
    #[test]
    fn memory_that_ran_out_is_not_a_wrong_call() {
        let source = || "the driver's".into();
        let description = String::new;
        for (error, fault) in [
            (
                wgpu::Error::OutOfMemory { source: source() },
                GraphicsFault::OutOfMemory,
            ),
            (
                wgpu::Error::Validation {
                    source: source(),
                    description: description(),
                },
                GraphicsFault::WrongCall,
            ),
            (
                wgpu::Error::Internal {
                    source: source(),
                    description: description(),
                },
                GraphicsFault::Internal,
            ),
        ] {
            assert_eq!(GraphicsFault::of(&error), fault);
        }
    }

    /// A buffer that the library refuses: it can be mapped to read and to write.
    pub(crate) fn wrong_call(device: &wgpu::Device) {
        let _ = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("a wrong buffer"),
            size: 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE,
            mapped_at_creation: false,
        });
    }

    #[test]
    fn an_error_that_nobody_asked_for_is_kept_and_does_not_panic() {
        let (device, _queue) = wgpu::Device::noop(&Default::default());
        let errors = Errors::watch(&device);
        assert!(!errors.any() && errors.take().is_none());
        errors.step();
        let line = line!() - 1;
        wrong_call(&device);
        wrong_call(&device);
        assert!(errors.any());
        let error = errors.take().unwrap();
        assert_eq!(error.fault, GraphicsFault::WrongCall);
        assert_eq!((error.place.file(), error.place.line()), (file!(), line));
        assert!(error.words.contains("a wrong buffer"), "{}", error.words);
        // The second was its echo, and the next frame begins without one.
        assert!(!errors.any() && errors.take().is_none());
        wrong_call(&device);
        assert!(errors.any());
    }

    #[test]
    fn an_error_that_was_asked_for_is_its_askers() {
        let (device, _queue) = wgpu::Device::noop(&Default::default());
        let errors = Errors::watch(&device);
        let asked = device.push_error_scope(wgpu::ErrorFilter::Validation);
        wrong_call(&device);
        assert!(pollster::block_on(asked.pop()).is_some());
        assert!(!errors.any());
    }

    #[test]
    fn the_words_are_one_line_of_at_most_five_hundred_characters() {
        assert_eq!(
            cut("In a pass\r\n\n  a size\tis 0 "),
            "In a pass a size is 0"
        );
        let errors = Errors::default();
        errors.report(GraphicsFault::OutOfMemory, &"\u{e4}".repeat(2000));
        errors.report(GraphicsFault::WrongCall, "what follows from the first");
        let error = errors.take().unwrap();
        assert_eq!(error.words.chars().count(), 500);
        assert!(error.to_string().starts_with("out of graphics memory: "));
    }

    /// No window in tests: every way to the surface and the device sets its step first.
    #[test]
    fn each_step_of_the_renderer_is_told_before_it_is_done() {
        let source: String = include_str!("lib.rs").split_whitespace().collect();
        let (source, _) = source.split_once("#[cfg(test)]modtests{").unwrap();
        for step in [
            "self.surface.configure(&self.device,&self.config);",
            "self.painter.paint(",
            "self.painter.paint_prepared(",
            "page.draw(",
            "self.painter.tube_after_page(",
            "self.painter.paint_widgets(",
            "present_frame(||{",
            "self.painter.set_schemes(",
            "matchacquire_frame(||self.renderer.surface.get_current_texture())",
        ] {
            let mut found = 0;
            for (at, _) in source.match_indices(step) {
                assert!(source[..at].ends_with("errors.step();"), "{step}");
                found += 1;
            }
            assert!(found > 0, "{step}");
        }
        let start = source.split_once("fntry_backend<").unwrap().1;
        let watched = start.find("Errors::watch(&device)").unwrap();
        assert!(watched < start.find("configure(&surface,").unwrap());
    }
}
