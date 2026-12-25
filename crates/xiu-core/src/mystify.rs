//! Whether the animation behind the shell's text runs, and how it is turned off. What it draws is
//! the background scheme chosen (xiu-scheme's host runs it, xiu-demos brings the schemes: `ball`
//! first, a ball in a box behind the window, then `mystify`, moving lines as Windows' screen saver
//! of that name draws them); the shell's `mystify` command and `--no-animation` turn it on and off,
//! whichever scheme it is.

/// Whether another frame is asked for at once after this one: only while the animation runs, the
/// frame was presented and the window can be seen. Minimised, occluded, hidden or
/// failing, nothing more is drawn until something else asks (the rules a still frame keeps).
pub fn keeps_drawing(animation: bool, presented: bool, visible: bool) -> bool {
    animation && presented && visible
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_follow_one_another_only_while_animating_presented_and_seen() {
        assert!(keeps_drawing(true, true, true));
        assert!(!keeps_drawing(false, true, true));
        assert!(!keeps_drawing(true, false, true));
        assert!(!keeps_drawing(true, true, false));
    }
}
