//! The shell's grid on the surface, in physical pixels: the text's size at the monitor's scale,
//! its margins (the top one below the overlay's circle), how many columns and rows fit, where a
//! cell is, and the surface's size within what the graphics device can hold.

/// The text's size at scale 1 (a 96 DPI monitor), in pixels; it is multiplied by the monitor's
/// scale factor (2 at 192 DPI).
pub const DEFAULT_SIZE: u16 = 16;
pub const MIN_SIZE: u16 = 8;
pub const MAX_SIZE: u16 = 64;
pub const FONT_PX: f32 = DEFAULT_SIZE as f32;

/// The line height, as a multiple of the text's size.
const DEFAULT_LINE_HEIGHT: u16 = 130;
pub const LINE_HEIGHT: f32 = DEFAULT_LINE_HEIGHT as f32 / 100.;

/// The margin around the grid at scale 1, in pixels.
pub const MARGIN_PX: f32 = 6.0;

/// Store spacing in logical pixels and line height in hundredths of an em.
/// This keeps stored values and comparisons exact across scale changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleStyle {
    pub line_height: u16,
    pub letter_spacing: u16,
    pub padding: u16,
}

impl Default for ConsoleStyle {
    fn default() -> Self {
        Self {
            line_height: DEFAULT_LINE_HEIGHT,
            letter_spacing: 0,
            padding: MARGIN_PX as u16,
        }
    }
}

impl ConsoleStyle {
    pub fn valid(self) -> bool {
        (100..=200).contains(&self.line_height) && self.letter_spacing <= 16 && self.padding <= 64
    }
}

/// The effective settings of one grid. Size includes any tab-local zoom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Console {
    pub font: Option<String>,
    pub size: u16,
    pub style: ConsoleStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontKey {
    Larger,
    Smaller,
    Reset,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            font: None,
            size: DEFAULT_SIZE,
            style: ConsoleStyle::default(),
        }
    }
}

impl Console {
    pub fn zoom(&mut self, key: FontKey, base_size: u16) {
        self.size = match key {
            FontKey::Larger => self.size.saturating_add(1),
            FontKey::Smaller => self.size.saturating_sub(1),
            FontKey::Reset => base_size,
        }
        .clamp(MIN_SIZE, MAX_SIZE);
    }

    pub fn font_px(&self, scale: f64) -> f32 {
        (f32::from(self.size) * scale_of(scale)).max(6.0)
    }

    /// The face's measured advance is already in physical pixels. Round only
    /// after adding the scaled spacing, including on fractional-DPI monitors.
    pub fn cell(&self, scale: f64, advance: f32) -> CellSize {
        let extra = f32::from(self.style.letter_spacing) * scale_of(scale);
        let height = self.font_px(scale) * (f32::from(self.style.line_height) / 100.0);
        CellSize {
            width: (advance + extra).round().max(1.0) as u32,
            height: height.round().max(1.0) as u32,
        }
    }

    pub fn margins(&self, scale: f64) -> Margins {
        let padding = (f32::from(self.style.padding) * scale_of(scale)).round() as u32;
        Margins {
            top: crate::overlay::text_top_px(scale).max(padding),
            ..Margins::even(padding)
        }
    }
}

/// The text's size in physical pixels at `scale` (never under 6 pixels).
pub fn font_px(scale: f64) -> f32 {
    Console::default().font_px(scale)
}

/// The margin in physical pixels at `scale`.
pub fn margin_px(scale: f64) -> u32 {
    (MARGIN_PX * scale_of(scale)).round() as u32
}

/// A scale factor as given, or 1 when it is not a positive finite number.
fn scale_of(scale: f64) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale as f32
    } else {
        1.0
    }
}

/// The size of one cell (one column of one row), in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellSize {
    pub width: u32,
    pub height: u32,
}

/// The space around the grid on each side, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Margins {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Margins {
    /// The same margin on every side.
    pub fn even(margin: u32) -> Self {
        Margins {
            left: margin,
            top: margin,
            right: margin,
            bottom: margin,
        }
    }
}

/// The grid's margins at `scale`: [`margin_px`] on the left, right and bottom, and on top the band
/// the overlay's circle and its target sit in ([`crate::overlay::text_top_px`]: 35 at scale 1), so
/// no text is drawn under either.
pub fn margins(scale: f64) -> Margins {
    Console::default().margins(scale)
}

/// How many columns and rows fit on a surface of `size` inside `margins`: never fewer than one
/// of each.
pub fn grid_size(size: (u32, u32), cell: CellSize, margins: Margins) -> (usize, usize) {
    let fit = |space: u32, before: u32, after: u32, cell: u32| {
        let room = space.saturating_sub(before.saturating_add(after));
        (room / cell.max(1)).max(1) as usize
    };
    (
        fit(size.0, margins.left, margins.right, cell.width),
        fit(size.1, margins.top, margins.bottom, cell.height),
    )
}

/// The top-left pixel of the cell at `row` and `col`.
pub fn cell_origin(row: usize, col: usize, cell: CellSize, margins: Margins) -> (u32, u32) {
    (
        margins.left + col as u32 * cell.width,
        margins.top + row as u32 * cell.height,
    )
}

/// The surface's size for a window of `size`, within the largest texture the device holds
/// (`max_side`, 2048 on some devices) and at least 1x1.
pub fn fit_surface(size: (u32, u32), max_side: u32) -> (u32, u32) {
    let max_side = max_side.max(1);
    (size.0.clamp(1, max_side), size.1.clamp(1, max_side))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_scales_style_once_and_keeps_the_overlay_clear() {
        let mut console = Console {
            size: 20,
            style: ConsoleStyle {
                line_height: 150,
                letter_spacing: 1,
                padding: 10,
            },
            ..Default::default()
        };
        assert_eq!(console.font_px(1.25), 25.);
        assert_eq!(
            console.cell(1.25, 14.4),
            CellSize {
                width: 16,
                height: 38
            }
        );
        assert_eq!(
            console.margins(1.25),
            Margins {
                top: crate::overlay::text_top_px(1.25),
                ..Margins::even(13)
            }
        );
        console.style.padding = 64;
        assert_eq!(console.margins(1.5), Margins::even(96));
        console.style.padding = 0;
        assert_eq!(
            console.margins(f64::NAN),
            Margins {
                top: 35,
                ..Margins::even(0)
            }
        );
        assert_eq!(
            console.cell(0., 0.),
            CellSize {
                width: 1,
                height: 30
            }
        );
        assert_eq!(
            Console::default().cell(1., 9.3),
            CellSize {
                width: 9,
                height: 21
            }
        );
    }

    #[test]
    fn the_text_is_scaled_to_the_monitor() {
        assert_eq!(font_px(1.0), 16.0);
        assert_eq!(font_px(1.5), 24.0);
        assert_eq!(font_px(2.0), 32.0);
        assert_eq!(margin_px(2.0), 12);
        // a scale that is not a number is taken as 1, and the text is never under 6 pixels
        assert_eq!(font_px(f64::NAN), 16.0);
        assert_eq!(font_px(0.0), 16.0);
        assert_eq!(font_px(0.1), 6.0);
    }

    #[test]
    fn the_grid_fits_whole_cells_inside_the_margin() {
        let cell = CellSize {
            width: 9,
            height: 21,
        };
        // 960 - 12 = 948 → 105 columns; 540 - 12 = 528 → 25 rows
        let six = Margins::even(6);
        assert_eq!(grid_size((960, 540), cell, six), (105, 25));
        assert_eq!(cell_origin(0, 0, cell, six), (6, 6));
        assert_eq!(cell_origin(2, 3, cell, six), (6 + 27, 6 + 42));
    }

    #[test]
    fn the_text_starts_below_the_overlay_s_circle() {
        let cell = CellSize {
            width: 9,
            height: 21,
        };
        let m = margins(1.0);
        assert_eq!(
            m,
            Margins {
                left: 6,
                top: 35,
                right: 6,
                bottom: 6
            }
        );
        // 540 - 35 - 6 = 499 → 23 rows; the columns as before
        assert_eq!(grid_size((960, 540), cell, m), (105, 23));
        assert_eq!(cell_origin(0, 0, cell, m), (6, 35));
        assert_eq!(
            margins(2.0),
            Margins {
                left: 12,
                top: 70,
                right: 12,
                bottom: 12
            }
        );
        // the first row is below the circle and its target square at every scale
        for s in [1.0, 1.25, 1.5, 2.0, 3.0] {
            let c = crate::overlay::circle(s);
            assert!(f64::from(margins(s).top) > c.target().3, "{s}");
        }
    }

    #[test]
    fn a_tiny_or_empty_surface_still_has_one_cell() {
        let cell = CellSize {
            width: 9,
            height: 21,
        };
        assert_eq!(grid_size((0, 0), cell, Margins::even(6)), (1, 1));
        assert_eq!(grid_size((0, 0), cell, margins(1.0)), (1, 1));
        assert_eq!(
            grid_size(
                (5, 5),
                CellSize {
                    width: 0,
                    height: 0
                },
                Margins::even(0)
            ),
            (5, 5)
        );
    }

    #[test]
    fn the_surface_stays_within_the_device_s_largest_texture() {
        assert_eq!(fit_surface((3840, 2160), 2048), (2048, 2048));
        assert_eq!(fit_surface((800, 600), 8192), (800, 600));
        assert_eq!(fit_surface((0, 0), 8192), (1, 1));
        assert_eq!(fit_surface((10, 10), 0), (1, 1));
    }
}
