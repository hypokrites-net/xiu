//! Colours that must be told apart, whatever a program or a palette makes of them.

use std::sync::LazyLock;

type Rgb = [u8; 3];

/// An sRGB-encoded channel in linear light.
pub(crate) fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG's relative luminance, 0 to 1.
pub(crate) fn luminance(rgb: Rgb) -> f32 {
    static LINEAR: LazyLock<[f32; 256]> =
        LazyLock::new(|| std::array::from_fn(|c| linear(c as f32 / 255.)));
    let [r, g, b] = rgb.map(|c| LINEAR[usize::from(c)]);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Whether two luminances have WCAG's contrast of 3 to 1.
pub(crate) fn readable(a: f32, b: f32) -> bool {
    a.max(b) + 0.05 >= 3. * (a.min(b) + 0.05)
}

/// `over` at `alpha` on `under`, rounded as in an 8-bit frame.
pub(crate) fn mix(under: Rgb, over: Rgb, alpha: u8) -> Rgb {
    let alpha = u32::from(alpha);
    std::array::from_fn(|i| {
        ((u32::from(over[i]) * alpha + u32::from(under[i]) * (255 - alpha) + 127) / 255) as u8
    })
}

/// `rgb` itself where it is readable on `ground`, else lighter or darker by the first step that is.
pub(crate) fn legible(rgb: Rgb, ground: f32) -> Rgb {
    (0..=255)
        .step_by(15)
        .flat_map(|step| [255, 0].map(|end| mix(rgb, [end; 3], step)))
        .find(|&c| readable(luminance(c), ground))
        .unwrap_or(rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_srgb_channel_is_given_in_linear_light() {
        assert_eq!(linear(0.0), 0.0);
        assert_eq!(linear(1.0), 1.0);
        assert!((linear(0.5) - 0.214_041_14).abs() < 1e-6);
    }

    #[test]
    fn a_readable_colour_is_kept_and_any_other_moves_the_least() {
        // what is right already is not touched
        assert_eq!(legible([220; 3], luminance([0; 3])), [220; 3]);
        assert_eq!(legible([89; 3], luminance([0; 3])), [99; 3]);
        assert_eq!(legible([90; 3], luminance([0; 3])), [90; 3]);
        // the nearer way out, light or dark, with the hue it had
        assert_eq!(legible([160; 3], luminance([124; 3])), [221; 3]);
        assert_eq!(legible([100; 3], luminance([124; 3])), [47; 3]);
        assert_eq!(legible([255, 170, 67], luminance([255; 3])), [195, 130, 51]);
        // every ground has one
        for ground in 0..=255u8 {
            for rgb in [[ground; 3], [ground, 0, 255], [0, ground, 0]] {
                let ground = luminance([ground; 3]);
                assert!(readable(luminance(legible(rgb, ground)), ground));
            }
        }
    }

    #[test]
    fn three_to_one_is_measured_as_the_schemes_measure_it() {
        for a in (0..=255u8).step_by(5) {
            for b in (0..=255).step_by(5) {
                let (a, b) = ([a, b, 90], [b, 60, a]);
                let ratio = xiu_scheme::Theme::contrast(a, b);
                if (ratio - 3.).abs() > 1e-4 {
                    assert_eq!(readable(luminance(a), luminance(b)), ratio > 3.);
                }
            }
        }
    }
}
