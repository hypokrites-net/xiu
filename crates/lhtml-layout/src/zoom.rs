//! CSS `zoom` (css-viewport-1 §5, the unprefixed zoom): a zoomed box lays out at the scaled
//! size. Each box's effective zoom is its own `zoom` times its parent box's, and every
//! absolute length of its style (box edges, sizes, offsets, gaps, radii, shadows, fonts, line
//! heights, spacing, grid tracks) is multiplied by it. Percentages and numbers stay as
//! they are: they resolve against lengths that are already zoomed.

use lhtml_css::ComputedValues;
use lhtml_css::properties::{
    ComputedCornerRadius, ComputedLineHeight, GridTrack, ObjectViewBox, TrackBreadth, VerticalAlign,
};
use lhtml_css::transform::TransformFunction;
use lhtml_css::values::{ComputedLength, ComputedLengthOrAuto, ComputedLengthOrNone, clamp_length};

/// A usable zoom factor: finite and positive, else 1.
pub(crate) fn factor(zoom: f32) -> f32 {
    if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 }
}

fn px(v: f32, z: f32) -> f32 {
    clamp_length(v * z)
}

fn length(l: ComputedLength, z: f32) -> ComputedLength {
    match l {
        ComputedLength::Px(v) => ComputedLength::Px(px(v, z)),
        ComputedLength::Percent(_) => l,
        ComputedLength::PercentageComparison(comparison, non_negative) => {
            ComputedLength::PercentageComparison(comparison.scaled(z), non_negative)
        }
        ComputedLength::Calc {
            px: v,
            percent,
            non_negative,
        } => ComputedLength::Calc {
            px: px(v, z),
            percent,
            non_negative,
        },
    }
}

fn or_auto(l: ComputedLengthOrAuto, z: f32) -> ComputedLengthOrAuto {
    match l {
        ComputedLengthOrAuto::Length(l) => ComputedLengthOrAuto::Length(length(l, z)),
        ComputedLengthOrAuto::AutoMin(v) => ComputedLengthOrAuto::AutoMin(px(v, z)),
        ComputedLengthOrAuto::FitContent(l) => ComputedLengthOrAuto::FitContent(length(l, z)),
        ComputedLengthOrAuto::Stretch(l) => ComputedLengthOrAuto::Stretch(length(l, z)),
        other => other,
    }
}

fn or_none(l: ComputedLengthOrNone, z: f32) -> ComputedLengthOrNone {
    match l {
        ComputedLengthOrNone::Length(l) => ComputedLengthOrNone::Length(length(l, z)),
        other => other,
    }
}

fn corner(c: ComputedCornerRadius, z: f32) -> ComputedCornerRadius {
    ComputedCornerRadius(length(c.0, z), length(c.1, z))
}

/// Multiplies every absolute length of `s` by the effective zoom.
pub(crate) fn scale(s: &mut ComputedValues, z: f32) {
    // Even finite, positive parent and child factors can multiply to infinity or zero.
    let z = factor(z);
    s.contain_intrinsic_width = s.contain_intrinsic_width.map(|v| px(v, z));
    s.text_control_width = s.text_control_width.map(|v| px(v, z));
    s.contain_intrinsic_height = s.contain_intrinsic_height.map(|v| px(v, z));
    for l in [
        &mut s.top,
        &mut s.right,
        &mut s.bottom,
        &mut s.left,
        &mut s.margin_top,
        &mut s.margin_right,
        &mut s.margin_bottom,
        &mut s.margin_left,
        &mut s.margin_inline_start,
        &mut s.margin_inline_end,
        &mut s.row_gap,
        &mut s.column_gap,
        &mut s.column_width,
        &mut s.column_height,
        &mut s.flex_basis,
        &mut s.width,
        &mut s.height,
        &mut s.min_width,
        &mut s.min_height,
    ] {
        *l = or_auto(*l, z);
    }
    s.max_width = or_none(s.max_width, z);
    s.max_height = or_none(s.max_height, z);
    for l in [
        &mut s.padding_top,
        &mut s.padding_right,
        &mut s.padding_bottom,
        &mut s.padding_left,
        &mut s.word_spacing,
        &mut s.stroke_width,
    ] {
        *l = length(*l, z);
    }
    for l in s.background_position.iter_mut().chain(s.object_position.iter_mut()) {
        *l = length(*l, z);
    }
    match &mut s.object_view_box {
        ObjectViewBox::None => {}
        ObjectViewBox::Inset(edges) | ObjectViewBox::Xywh(edges) => {
            for l in edges {
                *l = length(*l, z);
            }
        }
        ObjectViewBox::Rect(edges) => {
            for l in edges.iter_mut().flatten() {
                *l = length(*l, z);
            }
        }
    }
    for w in [
        &mut s.border_top_width,
        &mut s.border_right_width,
        &mut s.border_bottom_width,
        &mut s.border_left_width,
        &mut s.column_rule_width,
        &mut s.row_rule_width,
        &mut s.letter_spacing,
    ] {
        *w = px(*w, z);
    }
    for w in &mut s.border_spacing {
        *w = px(*w, z);
    }
    for c in [
        &mut s.border_top_left_radius,
        &mut s.border_top_right_radius,
        &mut s.border_bottom_right_radius,
        &mut s.border_bottom_left_radius,
    ] {
        *c = corner(*c, z);
    }
    for shadow in s.box_shadow.iter_mut().chain(s.text_shadow.iter_mut()) {
        shadow.x = px(shadow.x, z);
        shadow.y = px(shadow.y, z);
        shadow.blur = px(shadow.blur, z);
        shadow.spread = px(shadow.spread, z);
    }
    for f in [&mut s.translate, &mut s.rotate, &mut s.scale, &mut s.transform]
        .into_iter()
        .flatten()
    {
        *f = match *f {
            TransformFunction::Translate(x, y, depth) => {
                TransformFunction::Translate(length(x, z), length(y, z), px(depth, z))
            }
            TransformFunction::Perspective(depth) => TransformFunction::Perspective(depth.map(|d| px(d, z))),
            // a matrix's translations are numbers of CSS pixels, which zoom scales too
            TransformFunction::Matrix(mut m) => {
                for row in &mut m[..3] {
                    row[3] *= f64::from(z);
                }
                for v in &mut m[3][..3] {
                    *v /= f64::from(z);
                }
                TransformFunction::Matrix(m)
            }
        };
    }
    let origin = &mut s.transform_origin;
    (origin.x, origin.y, origin.z) = (length(origin.x, z), length(origin.y, z), px(origin.z, z));
    s.font_size = px(s.font_size, z).max(0.0);
    if let ComputedLineHeight::Px(v) = s.line_height {
        s.line_height = ComputedLineHeight::Px(px(v, z));
    }
    if let VerticalAlign::Length(l) = s.vertical_align {
        s.vertical_align = VerticalAlign::Length(length(l, z));
    }
    for list in [
        &mut s.grid_columns,
        &mut s.grid_rows,
        &mut s.grid_auto_columns,
        &mut s.grid_auto_rows,
    ] {
        let has_length = |track: &GridTrack| match track {
            GridTrack::MinMax(min, max) => [min, max].iter().any(|b| matches!(b, TrackBreadth::Length(_))),
            GridTrack::FitContent(_) => true,
        };
        if list.sizes.iter().any(has_length) {
            *list = list.map(|l| length(l, z));
        }
    }
}

/// Scales a replaced element's natural size by `z`: zoom applies to natural dimensions too
/// (an `<svg width="550">` in a zoomed section is 550 times the zoom wide).
pub(crate) fn image(image: &mut crate::box_tree::ImageInfo, z: f32) {
    let z = factor(z);
    image.width = px(image.width, z);
    image.height = px(image.height, z);
    if let Some(svg) = &mut image.svg {
        svg.width = svg.width.map(|w| px(w, z));
        svg.height = svg.height.map(|h| px(h, z));
    }
}
