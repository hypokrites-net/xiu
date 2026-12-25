//! Trace capture for the terminal's marker streams: none of what they hold may reach a log.

use std::sync::Mutex;

#[path = "../../xiu-term/tests/no_markers_in_logs.rs"]
mod stream;

struct Capture(Mutex<Vec<String>>);
static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        self.0
            .lock()
            .unwrap()
            .push(format!("{} {}", record.target(), record.args()));
    }
    fn flush(&self) {}
}

#[test]
fn no_marker_reaches_a_trace_record() {
    log::set_logger(&CAPTURE).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    log::trace!("capture is active");
    stream::marker_streams_reach_the_encoders_and_parser();
    stream::assert_no_markers(&CAPTURE.0.lock().unwrap());
}
