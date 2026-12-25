use super::*;
thread_local! {
    static CURRENT:Cell<Option<u64>>=const {Cell::new(None)};
    static PENDING:Cell<Option<u64>>=const {Cell::new(None)};
}

/// Scope an input dispatch. Attribute a coalesced frame to its oldest input.
pub struct Dispatch(Span);
pub fn dispatch() -> Dispatch {
    let timer = span("input.dispatch");
    if timer.1.is_some() {
        CURRENT.set(timer.1);
        if PENDING.get().is_none() {
            PENDING.set(timer.1)
        }
    }
    Dispatch(timer)
}
impl Drop for Dispatch {
    fn drop(&mut self) {
        if self.0.1.is_some() {
            CURRENT.set(None)
        }
    }
}
pub fn current() -> Option<u64> {
    if enabled() { CURRENT.get() } else { None }
}
pub fn presented() {
    if enabled() {
        since("input.to_present_estimate", PENDING.take())
    }
}
