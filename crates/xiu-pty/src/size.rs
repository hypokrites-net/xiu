//! A console's size in cells (and pixels, for a Unix pty's `TIOCSWINSZ`), clamped to a limit before it reaches the pty:
//! the console host allocates for what it is given.

/// The widest console Xiu asks for: 1,000 × 500 cells.
pub const MAX_COLS: u16 = 1000;
/// The tallest console Xiu asks for.
pub const MAX_ROWS: u16 = 500;

/// A size in cells, with the text area's pixels beside it (0 when unknown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub px_width: u16,
    pub px_height: u16,
}

impl Size {
    /// `cols` × `rows`, pixels unknown.
    pub const fn cells(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            px_width: 0,
            px_height: 0,
        }
    }

    /// Within 1..=1,000 columns and 1..=500 rows; the pixels kept as they are.
    pub fn clamped(self) -> Self {
        Self {
            cols: self.cols.clamp(1, MAX_COLS),
            rows: self.rows.clamp(1, MAX_ROWS),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_clamped_to_the_console_limit_and_never_to_nothing() {
        assert_eq!(Size::cells(5000, 9000).clamped(), Size::cells(1000, 500));
        assert_eq!(Size::cells(0, 0).clamped(), Size::cells(1, 1));
        let s = Size {
            cols: 120,
            rows: 30,
            px_width: 960,
            px_height: 600,
        };
        assert_eq!(s.clamped(), s);
    }
}
