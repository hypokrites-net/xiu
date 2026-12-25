//! A cell of the screen: 16 bytes, a character or a cluster's index, two colours, the style flags
//! and an index into the small table of what few cells carry (an underline colour, a link).

/// A colour as a cell keeps it: the default, a palette index (0-255) or RGB, in four bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default, PartialOrd, Ord)]
pub struct Color(pub u32);

/// What a [`Color`] holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorKind {
    Default,
    Indexed(u8),
    Rgb([u8; 3]),
}

impl Color {
    pub const DEFAULT: Color = Color(0);
    const INDEXED: u32 = 1 << 24;
    const RGB: u32 = 2 << 24;

    pub const fn indexed(i: u8) -> Color {
        Color(Self::INDEXED | i as u32)
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color(Self::RGB | (r as u32) << 16 | (g as u32) << 8 | b as u32)
    }

    pub fn kind(self) -> ColorKind {
        match self.0 >> 24 {
            0 => ColorKind::Default,
            1 => ColorKind::Indexed(self.0 as u8),
            _ => ColorKind::Rgb([(self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8]),
        }
    }
}

/// The cell's flags: the style a program set (SGR), and how a wide character spans two cells.
pub mod flags {
    pub const BOLD: u16 = 1;
    pub const FAINT: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    /// The underline's style in three bits: [`super::Underline`] as a number.
    pub const UL_SHIFT: u16 = 3;
    pub const UL_MASK: u16 = 7 << UL_SHIFT;
    pub const BLINK: u16 = 1 << 6;
    pub const INVERSE: u16 = 1 << 7;
    pub const INVISIBLE: u16 = 1 << 8;
    pub const STRIKE: u16 = 1 << 9;
    pub const OVERLINE: u16 = 1 << 10;
    /// The first cell of a wide character.
    pub const WIDE: u16 = 1 << 11;
    /// The second cell of a wide character: drawn by the first.
    pub const SPACER: u16 = 1 << 12;
    /// The blank left at a row's end when a wide character did not fit there and wrapped: not part of the text.
    pub const LEADING: u16 = 1 << 13;
    /// A protected cell (DECSCA 1, or SPA): DECSED and DECSEL leave it; every other erase does not look (xterm's DEC
    /// protection). Not a style: SGR 0 keeps it on the pen.
    pub const PROTECTED: u16 = 1 << 14;
    /// A written space whose rendition would otherwise look erased, for DECRQCRA.
    pub(crate) const DRAWN_SPACE: u16 = 1 << 15;
    /// Everything SGR sets.
    pub const STYLE: u16 =
        BOLD | FAINT | ITALIC | UL_MASK | BLINK | INVERSE | INVISIBLE | STRIKE | OVERLINE;
}

/// The underline styles of SGR 4 and 4:0 to 4:5.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Underline {
    None = 0,
    Single = 1,
    Double = 2,
    Curly = 3,
    Dotted = 4,
    Dashed = 5,
}

/// The high bit of [`Cell::ch`]: the rest is an index into the tab's cluster table, not a character.
pub const CLUSTER_BIT: u32 = 1 << 31;

/// One cell. 16 bytes (a test pins it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(C)]
pub struct Cell {
    /// A character, or [`CLUSTER_BIT`] with the index of the cluster (a character and its combining marks).
    pub ch: u32,
    pub fg: Color,
    pub bg: Color,
    pub flags: u16,
    /// An index into the tab's extras (underline colour and link); 0 for none.
    pub extra: u16,
}

const _: () = assert!(std::mem::size_of::<Cell>() == 16);

impl Cell {
    pub const BLANK: Cell = Cell {
        ch: ' ' as u32,
        fg: Color::DEFAULT,
        bg: Color::DEFAULT,
        flags: 0,
        extra: 0,
    };

    /// Zero exactly when the cell is [`Cell::BLANK`], without a branch (a row's scan ORs eight at a time).
    #[inline]
    pub fn differs_from_blank(&self) -> u32 {
        let b = Cell::BLANK;
        (self.ch ^ b.ch)
            | (self.fg.0 ^ b.fg.0)
            | (self.bg.0 ^ b.bg.0)
            | (self.flags ^ b.flags) as u32
            | (self.extra ^ b.extra) as u32
    }

    /// An erased cell: blank, with the pen's background (`bce`).
    pub const fn erased(bg: Color) -> Cell {
        Cell {
            ch: ' ' as u32,
            fg: Color::DEFAULT,
            bg,
            flags: 0,
            extra: 0,
        }
    }

    pub fn is_cluster(&self) -> bool {
        self.ch & CLUSTER_BIT != 0
    }

    /// The cell's character when it is not a cluster.
    pub fn char(&self) -> Option<char> {
        if self.is_cluster() {
            None
        } else {
            char::from_u32(self.ch)
        }
    }

    /// An erased blank: a space with no style and no extra, in the default foreground, whatever its background (what
    /// ED, EL and ECH leave, `bce`).
    pub fn is_erased_blank(&self) -> bool {
        self.ch == ' ' as u32
            && self.fg == Color::DEFAULT
            && self.flags & !flags::DRAWN_SPACE == 0
            && self.extra == 0
    }

    pub(crate) fn with_drawn_space(mut self) -> Self {
        if self.is_erased_blank() {
            self.flags |= flags::DRAWN_SPACE;
        }
        self
    }

    /// Nothing a program wrote (ED 2's test of what to keep): an erased blank, or the pad a wide character left at a
    /// row's end when it did not fit and wrapped ([`flags::LEADING`], not part of the text).
    pub fn holds_no_output(&self) -> bool {
        self.ch == ' ' as u32
            && self.fg == Color::DEFAULT
            && self.flags & !(flags::LEADING | flags::DRAWN_SPACE) == 0
            && self.extra == 0
    }

    /// A blank with nothing a reader or a reflow must keep: a space in the default colours, no style, no extra.
    pub fn is_plain_blank(&self) -> bool {
        self.ch == ' ' as u32
            && self.fg == Color::DEFAULT
            && self.bg == Color::DEFAULT
            && self.flags & !(flags::LEADING | flags::DRAWN_SPACE) == 0
            && self.extra == 0
    }

    pub fn is_spacer(&self) -> bool {
        self.flags & flags::SPACER != 0
    }

    pub fn is_wide(&self) -> bool {
        self.flags & flags::WIDE != 0
    }
}

/// What the next printed character takes: its colours, its style, and its extras (underline colour, link).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Pen {
    pub fg: Color,
    pub bg: Color,
    /// Only [`flags::STYLE`] bits and [`flags::PROTECTED`].
    pub flags: u16,
    pub ul: Color,
    /// The link table's id, 0 for none.
    pub link: u16,
    /// The extras' index for (`ul`, `link`), kept in step with them.
    pub extra: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_16_bytes() {
        assert_eq!(std::mem::size_of::<Cell>(), 16);
    }

    #[test]
    fn colours_round_trip() {
        assert_eq!(Color::DEFAULT.kind(), ColorKind::Default);
        assert_eq!(Color::indexed(200).kind(), ColorKind::Indexed(200));
        assert_eq!(Color::rgb(1, 2, 3).kind(), ColorKind::Rgb([1, 2, 3]));
        assert_ne!(Color::indexed(0), Color::DEFAULT);
    }
}
