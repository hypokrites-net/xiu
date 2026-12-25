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

/// WCAG's contrast of two luminances, 1 to 21.
pub(crate) fn ratio(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// What text asks of the ground it stands on: WCAG's 4.5 to 1.
pub(crate) const TEXT: f32 = 4.5;

/// How much of `ground` there must be under `ink`, of 255 and no less than `least`, for the ink to
/// be read on a ground that lets through what is behind it. Behind it can be anything from black
/// to `behind` (in levels: 255 is white, more where light is added to it). The ink keeps
/// [`TEXT`], or the contrast it has on the whole ground where that is less: a ground that is all
/// there always does.
pub(crate) fn strength(ink: Rgb, ground: Rgb, least: u8, behind: f32) -> u8 {
    let ink = luminance(ink);
    let wanted = ratio(ink, luminance(ground)).min(TEXT);
    let seen = |share: u8, behind: f32| {
        let share = f32::from(share) / 255.;
        let level = |c: u8| (f32::from(c) * share + behind * (1. - share)).round();
        luminance(ground.map(|c| level(c).clamp(0., 255.) as u8))
    };
    // Lighter than all that can be seen under it, or darker than all of it.
    let read = |share: u8| {
        let (dark, light) = (seen(share, 0.), seen(share, behind));
        (ink >= light && ratio(ink, light) >= wanted) || (ink <= dark && ratio(ink, dark) >= wanted)
    };
    if read(least) {
        return least;
    }
    // More ground never reads worse: the first share that reads is found by halving.
    let (mut short, mut enough) = (least, 255);
    while enough - short > 1 {
        let middle = short + (enough - short) / 2;
        if read(middle) {
            enough = middle;
        } else {
            short = middle;
        }
    }
    enough
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ground` at `share` of 255 over `behind`, as a desktop composes it.
    fn through(ground: Rgb, share: u8, behind: Rgb) -> Rgb {
        mix(behind, ground, share)
    }

    #[test]
    fn text_keeps_its_contrast_on_a_ground_that_lets_white_and_black_through() {
        let plain = [196; 3];
        // the usual text on black: about two thirds of the ground are enough on white
        let needed = strength(plain, [0; 3], 77, 255.);
        assert!((165..=180).contains(&needed), "{needed}");
        for behind in [[255; 3], [0; 3], [128; 3], [255, 0, 0]] {
            let seen = luminance(through([0; 3], needed, behind));
            assert!(ratio(luminance(plain), seen) >= TEXT, "{behind:?}");
        }
        // one step less is not enough on white
        let seen = luminance(through([0; 3], needed - 2, [255; 3]));
        assert!(ratio(luminance(plain), seen) < TEXT);
        // a ground that is stronger already is left as it is
        assert_eq!(strength(plain, [0; 3], 217, 255.), 217);
        assert_eq!(strength(plain, [0; 3], 255, 255.), 255);
        // brighter text needs less, dimmer text more
        assert!(strength([255; 3], [0; 3], 77, 255.) < needed);
        assert!(strength([140; 3], [0; 3], 77, 255.) > needed);
        // light added behind the ground (a scheme's) asks for more of it
        assert!(strength(plain, [0; 3], 77, 311.) > needed);
    }

    #[test]
    fn dark_text_on_a_light_ground_is_kept_from_the_dark_behind_it() {
        let (ink, paper) = ([40; 3], [225; 3]);
        let needed = strength(ink, paper, 77, 255.);
        assert!(needed > 77 && needed < 255, "{needed}");
        for behind in [[0; 3], [255; 3], [90; 3]] {
            let seen = luminance(through(paper, needed, behind));
            assert!(ratio(luminance(ink), seen) >= TEXT, "{behind:?}");
        }
        let seen = luminance(through(paper, needed - 2, [0; 3]));
        assert!(ratio(luminance(ink), seen) < TEXT);
    }

    #[test]
    fn text_that_is_dim_on_the_whole_ground_gets_all_of_it() {
        // under 4.5 to 1 on black: nothing behind it may take more away
        let dim = [85; 3];
        assert!(ratio(luminance(dim), 0.) < TEXT);
        assert_eq!(strength(dim, [0; 3], 77, 255.), 255);
        // the colour of its own ground cannot be helped: no more ground for it
        assert_eq!(strength([0; 3], [0; 3], 77, 255.), 77);
    }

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
