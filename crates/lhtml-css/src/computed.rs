//! Computed values as text, as CSSOM serialises them.
//!
//! `KINDS` has a line for every longhand: which kind of value it is and where the value is.
//! How a kind is written stands once, in `Kind::write`. A property whose field in
//! [`ComputedValues`] drops part of its value is written from the declaration's own component
//! values instead, which the cascade keeps with their lengths in px.
//!
//! What needs a box is not here: the engine knows the used sizes and asks this module only for
//! the rest.

use std::fmt::Write;
use std::sync::Arc;

use crate::properties::*;
use crate::serialize::{write_ident, write_string, write_values};
use crate::syntax::{BlockKind, ComponentValue, Token, parse_component_values};
use crate::values::{
    Color, ComputedBoxShadow, ComputedLength, ComputedLengthOrAuto, ComputedLengthOrNone, FontUnitMetrics,
    IntrinsicWidth, LengthContext, LengthUnit, MixedKind, Rgba, ValueParser, angle_unit, named_color,
};
use LonghandId as L;

mod specified;

pub use specified::initial;
pub(crate) use specified::{declared, said, said_shorthand, specified};

type Style = ComputedValues;

/// What is not in the computed values themselves.
#[derive(Clone, Copy)]
pub struct Links<'a> {
    /// The address of the image with this index.
    pub image: &'a dyn Fn(usize) -> Option<String>,
}

impl Links<'_> {
    pub const NONE: Links<'static> = Links { image: &|_| None };
}

/// The kinds of value, each with the way to it.
enum Kind {
    Word(fn(&Style) -> &'static str),
    Color(fn(&Style) -> Color),
    /// `None` is the word.
    ColorOr(fn(&Style) -> Option<Color>, &'static str),
    Px(fn(&Style) -> f32),
    PxOr(fn(&Style) -> Option<f32>, &'static str),
    Number(fn(&Style) -> f32),
    IntegerOr(fn(&Style) -> Option<i32>, &'static str),
    Length(fn(&Style) -> ComputedLength),
    /// `auto` is the word.
    LengthOr(fn(&Style) -> ComputedLengthOrAuto, &'static str),
    MaxLength(fn(&Style) -> ComputedLengthOrNone),
    Pair(fn(&Style) -> [ComputedLength; 2]),
    Radius(fn(&Style) -> ComputedCornerRadius),
    /// Shadows, with their spread or without.
    Shadows(fn(&Style) -> &[ComputedBoxShadow], bool),
    /// In milliseconds.
    Times(fn(&Style) -> &[f32]),
    /// A list of an animation property, or its initial value when it is empty.
    List(fn(&Style, &mut String), &'static str),
    Easings(fn(&Style) -> &[AnimationTimingFunction]),
    GridLine(fn(&Style) -> &GridLine),
    Counters(fn(&Style) -> &[Counter]),
    /// Words that can stand together; the word when there are none.
    Words(fn(&Style) -> Vec<&'static str>, &'static str),
    /// A string, or the word.
    TextOr(fn(&Style) -> Option<&str>, &'static str),
    Images(fn(&Style, &Links<'_>, &mut String)),
    /// A form that only this property has.
    Own(fn(&Style, &mut String)),
}

fn word<T: Keyword>(value: T) -> &'static str {
    value.word()
}

/// `yes` words of a list of (whether, word).
fn chosen<const N: usize>(words: [(bool, &'static str); N]) -> Vec<&'static str> {
    words
        .into_iter()
        .filter(|(yes, _)| *yes)
        .map(|(_, word)| word)
        .collect()
}

/// The word of an alignment; one at its initial value is `normal` (css-align-3), which layout
/// keeps as what it means.
fn content(value: Alignment, initial: Alignment) -> &'static str {
    if value == initial { "normal" } else { value.word() }
}

const KINDS: &[(LonghandId, Kind)] = {
    use Kind::*;
    &[
        (L::Display, Word(|s| word(s.display))),
        (L::Float, Word(|s| word(s.float))),
        (L::Clear, Word(|s| word(s.clear))),
        (L::Position, Word(|s| word(s.position))),
        (L::ZIndex, IntegerOr(|s| s.z_index, "auto")),
        (L::Cursor, Own(cursor)),
        (L::PointerEvents, Word(pointer_events)),
        (L::Top, LengthOr(|s| s.top, "auto")),
        (L::Right, LengthOr(|s| s.right, "auto")),
        (L::Bottom, LengthOr(|s| s.bottom, "auto")),
        (L::Left, LengthOr(|s| s.left, "auto")),
        (L::OverflowX, Word(|s| word(s.overflow_x))),
        (L::OverflowY, Word(|s| word(s.overflow_y))),
        (L::OverflowClipMargin, Own(overflow_clip_margin)),
        (L::ScrollbarWidth, Word(|s| word(s.scrollbar_width))),
        (
            L::ScrollbarColor,
            Own(|s, out| match s.scrollbar_color {
                None => out.push_str("auto"),
                Some([thumb, track]) => {
                    color(s.resolve_color(thumb), out);
                    out.push(' ');
                    color(s.resolve_color(track), out);
                }
            }),
        ),
        (L::ScrollMarkerGroup, Word(|s| word(s.scroll_marker_group))),
        (L::BreakBefore, Word(|s| word(s.break_before))),
        (L::BreakAfter, Word(|s| word(s.break_after))),
        (
            L::ScrollTargetGroup,
            Word(|s| if s.scroll_target_group { "auto" } else { "none" }),
        ),
        (L::TextOverflow, Own(text_overflow)),
        (L::MaxLines, Own(max_lines)),
        (L::BlockEllipsis, Own(block_ellipsis)),
        (L::Continue, Word(|s| word(s.clamp_continue))),
        (
            L::WebkitBoxOrient,
            Word(|s| {
                if s.webkit_box_vertical {
                    "vertical"
                } else {
                    "horizontal"
                }
            }),
        ),
        (
            L::WebkitBoxAlign,
            Word(|s| word(s.webkit_box_align).trim_start_matches("flex-")),
        ),
        (L::OverscrollBehaviorX, Word(|s| word(s.overscroll_behavior_x))),
        (L::OverscrollBehaviorY, Word(|s| word(s.overscroll_behavior_y))),
        (L::MarginTop, LengthOr(|s| s.margin_top, "auto")),
        (L::MarginRight, LengthOr(|s| s.margin_right, "auto")),
        (L::MarginBottom, LengthOr(|s| s.margin_bottom, "auto")),
        (L::MarginLeft, LengthOr(|s| s.margin_left, "auto")),
        (L::MarginInlineStart, LengthOr(|s| s.margin_inline_start, "auto")),
        (L::MarginInlineEnd, LengthOr(|s| s.margin_inline_end, "auto")),
        (L::MarginBlockStart, LengthOr(|s| s.margin_block_start, "auto")),
        (L::MarginBlockEnd, LengthOr(|s| s.margin_block_end, "auto")),
        // Track lists are kept as they were written, so these are the initial values.
        (L::GridTemplateColumns, Word(|_| "none")),
        (L::GridTemplateRows, Word(|_| "none")),
        (L::GridColumnStart, GridLine(|s| &s.grid_column_start)),
        (L::GridColumnEnd, GridLine(|s| &s.grid_column_end)),
        (L::GridRowStart, GridLine(|s| &s.grid_row_start)),
        (L::GridRowEnd, GridLine(|s| &s.grid_row_end)),
        (L::JustifyItems, Word(|s| word(s.justify_items))),
        (L::JustifySelf, Word(|s| word(s.justify_self))),
        (L::GridTemplateAreas, Own(grid_areas)),
        (L::GridLanesDirection, Words(grid_lanes_direction, "normal")),
        (
            L::GridLanesPack,
            Word(|s| if s.grid_lanes_dense { "dense" } else { "normal" }),
        ),
        (L::FitTolerance, Own(fit_tolerance)),
        (
            L::GridAutoFlow,
            Words(
                |s| chosen([(s.grid_flow.column, "column"), (s.grid_flow.dense, "dense")]),
                "row",
            ),
        ),
        (L::GridAutoColumns, Word(|_| "auto")),
        (L::GridAutoRows, Word(|_| "auto")),
        (L::AspectRatio, Own(aspect_ratio)),
        (L::FlexDirection, Word(|s| word(s.flex_direction))),
        (L::FlexWrap, Word(flex_wrap)),
        (L::FlexLineCount, IntegerOr(|s| Some(s.flex_line_count), "")),
        (L::FlexGrow, Number(|s| s.flex_grow)),
        (L::FlexShrink, Number(|s| s.flex_shrink)),
        (L::Order, IntegerOr(|s| Some(s.order), "")),
        (L::AlignItems, Word(|s| word(s.align_items))),
        (L::AlignSelf, Word(|s| word(s.align_self))),
        (L::AlignContent, Word(|s| content(s.align_content, Alignment::Stretch))),
        (
            L::JustifyContent,
            Word(|s| content(s.justify_content, Alignment::FlexStart)),
        ),
        (L::FlexBasis, LengthOr(|s| s.flex_basis, "auto")),
        (L::RowGap, LengthOr(|s| s.row_gap, "normal")),
        (L::ColumnGap, LengthOr(|s| s.column_gap, "normal")),
        (L::ColumnCount, IntegerOr(|s| s.column_count, "auto")),
        (L::ColumnWidth, LengthOr(|s| s.column_width, "auto")),
        (L::ColumnRuleWidth, Px(|s| s.column_rule_width)),
        (L::ColumnRuleStyle, Word(|s| word(s.column_rule_style))),
        (L::ColumnRuleColor, Color(|s| s.column_rule_color)),
        (L::RowRuleWidth, Px(|s| s.row_rule_width)),
        (L::RowRuleStyle, Word(|s| word(s.row_rule_style))),
        (L::RowRuleColor, Color(|s| s.row_rule_color)),
        (L::ColumnHeight, LengthOr(|s| s.column_height, "auto")),
        (L::ColumnWrap, Word(|s| word(s.column_wrap))),
        (L::ColumnFill, Word(|s| word(s.column_fill))),
        (L::ColumnSpan, Word(|s| word(s.column_span))),
        (L::BreakInside, Word(|s| word(s.break_inside))),
        (L::Orphans, IntegerOr(|s| Some(s.orphans), "")),
        (L::Widows, IntegerOr(|s| Some(s.widows), "")),
        (L::PaddingTop, Length(|s| s.padding_top)),
        (L::PaddingRight, Length(|s| s.padding_right)),
        (L::PaddingBottom, Length(|s| s.padding_bottom)),
        (L::PaddingLeft, Length(|s| s.padding_left)),
        (L::PaddingInlineStart, Length(|s| s.padding_inline_start)),
        (L::PaddingInlineEnd, Length(|s| s.padding_inline_end)),
        (L::PaddingBlockStart, Length(|s| s.padding_block_start)),
        (L::PaddingBlockEnd, Length(|s| s.padding_block_end)),
        (L::OutlineWidth, Px(|s| s.outline_width)),
        (
            L::OutlineStyle,
            Word(|s| match s.outline_style {
                OutlineStyle::Auto => "auto",
                OutlineStyle::Line(style) => word(style),
            }),
        ),
        (L::AccentColor, ColorOr(|s| s.accent_color, "auto")),
        // `auto` is the text's colour for every style but `auto`, where the user agent has the say.
        (
            L::OutlineColor,
            Color(|s| s.outline_color.unwrap_or(crate::values::Color::CurrentColor)),
        ),
        (L::OutlineOffset, PxOr(|s| s.outline_offset, "inset")),
        (L::BorderTopWidth, Px(|s| s.border_top_width)),
        (L::BorderRightWidth, Px(|s| s.border_right_width)),
        (L::BorderBottomWidth, Px(|s| s.border_bottom_width)),
        (L::BorderLeftWidth, Px(|s| s.border_left_width)),
        (L::BorderTopStyle, Word(|s| word(s.border_top_style))),
        (L::BorderRightStyle, Word(|s| word(s.border_right_style))),
        (L::BorderBottomStyle, Word(|s| word(s.border_bottom_style))),
        (L::BorderLeftStyle, Word(|s| word(s.border_left_style))),
        (L::BorderTopColor, Color(|s| s.border_top_color)),
        (L::BorderRightColor, Color(|s| s.border_right_color)),
        (L::BorderBottomColor, Color(|s| s.border_bottom_color)),
        (L::BorderLeftColor, Color(|s| s.border_left_color)),
        (L::BorderInlineStartWidth, Px(|s| s.border_inline_start_width)),
        (L::BorderInlineEndWidth, Px(|s| s.border_inline_end_width)),
        (L::BorderBlockStartWidth, Px(|s| s.border_block_start_width)),
        (L::BorderBlockEndWidth, Px(|s| s.border_block_end_width)),
        (L::BorderInlineStartStyle, Word(|s| word(s.border_inline_start_style))),
        (L::BorderInlineEndStyle, Word(|s| word(s.border_inline_end_style))),
        (L::BorderBlockStartStyle, Word(|s| word(s.border_block_start_style))),
        (L::BorderBlockEndStyle, Word(|s| word(s.border_block_end_style))),
        (L::BorderInlineStartColor, Color(|s| s.border_inline_start_color)),
        (L::BorderInlineEndColor, Color(|s| s.border_inline_end_color)),
        (L::BorderBlockStartColor, Color(|s| s.border_block_start_color)),
        (L::BorderBlockEndColor, Color(|s| s.border_block_end_color)),
        (L::BorderTopLeftRadius, Radius(|s| s.border_top_left_radius)),
        (L::BorderTopRightRadius, Radius(|s| s.border_top_right_radius)),
        (L::BorderBottomRightRadius, Radius(|s| s.border_bottom_right_radius)),
        (L::BorderBottomLeftRadius, Radius(|s| s.border_bottom_left_radius)),
        (L::Width, LengthOr(|s| s.width, "auto")),
        (L::Height, LengthOr(|s| s.height, "auto")),
        (L::MinWidth, LengthOr(|s| s.min_width, "auto")),
        (L::MinHeight, LengthOr(|s| s.min_height, "auto")),
        (L::MaxWidth, MaxLength(|s| s.max_width)),
        (L::MaxHeight, MaxLength(|s| s.max_height)),
        (L::InlineSize, LengthOr(|s| s.inline_size, "auto")),
        (L::BlockSize, LengthOr(|s| s.block_size, "auto")),
        (L::MinInlineSize, LengthOr(|s| s.min_inline_size, "auto")),
        (L::MinBlockSize, LengthOr(|s| s.min_block_size, "auto")),
        (L::MaxInlineSize, MaxLength(|s| s.max_inline_size)),
        (L::MaxBlockSize, MaxLength(|s| s.max_block_size)),
        (L::BoxSizing, Word(|s| word(s.box_sizing))),
        (
            L::Contain,
            Words(
                |s| {
                    chosen([
                        (s.contain.size, "size"),
                        (s.contain.inline_size, "inline-size"),
                        (s.contain.paint, "paint"),
                    ])
                },
                "none",
            ),
        ),
        (L::ContainIntrinsicWidth, PxOr(|s| s.contain_intrinsic_width, "none")),
        (L::ContainIntrinsicHeight, PxOr(|s| s.contain_intrinsic_height, "none")),
        (
            L::ContainIntrinsicInlineSize,
            PxOr(|s| s.contain_intrinsic_inline_size, "none"),
        ),
        (
            L::ContainIntrinsicBlockSize,
            PxOr(|s| s.contain_intrinsic_block_size, "none"),
        ),
        (L::ContentVisibility, Word(|s| word(s.content_visibility))),
        (L::TableLayout, Word(|s| word(s.table_layout))),
        (L::BorderCollapse, Word(|s| word(s.border_collapse))),
        (L::EmptyCells, Word(|s| word(s.empty_cells))),
        (
            L::CaptionSide,
            Word(|s| if s.caption_bottom { "bottom" } else { "top" }),
        ),
        (L::BorderSpacing, Own(border_spacing)),
        (L::ColorScheme, Own(color_scheme)),
        (L::TextFillColor, Color(|s| s.text_fill_color)),
        (L::Color, Color(|s| crate::values::Color::Rgba(s.color))),
        (L::BackgroundColor, Color(|s| s.background_color)),
        (L::BoxShadow, Shadows(|s| &s.box_shadow, true)),
        (L::TextShadow, Shadows(|s| &s.text_shadow, false)),
        (
            L::ListStyleImage,
            Images(|s, links, out| match &s.list_style_image {
                Some((slots, _)) => match slots.first() {
                    Some(&index) => image(index, links, out),
                    None => out.push_str("none"),
                },
                None => out.push_str("none"),
            }),
        ),
        (
            L::BackgroundImage,
            Images(|s, links, out| image_layers(&s.background_image, links, out)),
        ),
        (
            L::MaskImage,
            Images(|s, links, out| image_layers(&s.mask_image, links, out)),
        ),
        (
            L::BackgroundPosition,
            Own(|s, out| layers(&s.background_position, out, |p, out| pair(*p, out))),
        ),
        (L::ObjectFit, Word(|s| word(s.object_fit))),
        (L::ObjectPosition, Pair(|s| s.object_position)),
        (L::ObjectViewBox, Own(object_view_box)),
        (
            L::BackgroundSize,
            Own(|s, out| layers(&s.background_size, out, background_size)),
        ),
        (
            L::BackgroundOrigin,
            Own(|s, out| layers(&s.background_origin, out, |v, out| out.push_str(word(*v)))),
        ),
        (
            L::BackgroundClip,
            Own(|s, out| {
                layers(&s.background_clip, out, |v, out| {
                    out.push_str(match v {
                        BackgroundClip::Box(v) => word(*v),
                        BackgroundClip::Text => "text",
                        BackgroundClip::BorderArea => "border-area",
                    })
                })
            }),
        ),
        (
            L::BackgroundBlendMode,
            Own(|s, out| layers(&s.background_blend_mode, out, |v, out| out.push_str(word(*v)))),
        ),
        (L::Transform, Own(|s, out| matrix(s.transform_only(0., 0.), out))),
        (
            L::TransformOrigin,
            Own(|s, out| {
                let origin = &s.transform_origin;
                pair([origin.x, origin.y], out);
                if origin.z != 0. {
                    out.push(' ');
                    px(origin.z, out);
                }
            }),
        ),
        // Written from the declaration, so these are the initial values.
        (L::Translate, Word(|_| "none")),
        (L::Rotate, Word(|_| "none")),
        (L::Scale, Word(|_| "none")),
        (L::TransformBox, Word(|s| s.transform_box.word())),
        // The cascade puts these two into `background-position`.
        (
            L::BackgroundPositionX,
            Own(|s, out| layers(&s.background_position, out, |p, out| length(p[0], out))),
        ),
        (
            L::BackgroundPositionY,
            Own(|s, out| layers(&s.background_position, out, |p, out| length(p[1], out))),
        ),
        (
            L::ContainerType,
            Word(|s| ["normal", "inline-size", "size"][usize::from(s.container_type.min(2))]),
        ),
        (
            L::BackgroundAttachment,
            Own(|s, out| layers(&s.background_attachment, out, |v, out| out.push_str(word(*v)))),
        ),
        (
            L::BackgroundRepeat,
            Own(|s, out| layers(&s.background_repeat, out, background_repeat)),
        ),
        (L::FontFamily, Own(|s, out| listed(&s.font_family, out, font_family))),
        (L::FontSize, Px(|s| s.font_size)),
        (L::FontPalette, Own(|s, out| font_palette(&s.font_palette, out))),
        (L::FontSizeAdjust, Own(font_size_adjust)),
        (L::FontWeight, Number(|s| s.font_weight.into())),
        (
            L::FontStyle,
            Own(|s, out| match s.font_style {
                FontStyle::ObliqueAngle(angle) => {
                    let _ = write!(out, "oblique {angle}deg");
                }
                style => out.push_str(word(style)),
            }),
        ),
        (
            L::FontStretch,
            Length(|s| ComputedLength::Percent(s.font_stretch / 100.)),
        ),
        (L::FontOpticalSizing, Word(|s| word(s.font_optical_sizing))),
        (L::FontVariationSettings, Own(font_variation_settings)),
        (L::FontVariantPosition, Word(|s| s.font_variant_position)),
        (L::FontVariantEmoji, Word(|s| s.font_variant_emoji)),
        (
            L::FontLanguageOverride,
            Own(|s, out| match &s.font_language_override {
                Some(tag) => write_string(out, tag),
                None => out.push_str("normal"),
            }),
        ),
        (L::FontKerning, Word(|s| s.font_kerning)),
        (
            L::FontVariantEastAsian,
            Words(|s| s.font_variant_east_asian.to_vec(), "normal"),
        ),
        (
            L::FontVariantLigatures,
            Words(|s| s.font_variant_ligatures.to_vec(), "normal"),
        ),
        (
            L::FontVariantAlternates,
            Own(|s, out| {
                if s.font_variant_alternates.is_empty() {
                    out.push_str("normal");
                }
                for (i, (kind, names)) in s.font_variant_alternates.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    out.push_str(kind);
                    if !names.is_empty() {
                        out.push('(');
                        listed(names, out, |name, out| write_ident(out, name));
                        out.push(')');
                    }
                }
            }),
        ),
        (
            L::FontFeatureSettings,
            Own(|s, out| {
                if s.font_feature_settings.is_empty() {
                    out.push_str("normal");
                }
                listed(
                    &s.font_feature_settings.iter().collect::<Vec<_>>(),
                    out,
                    |(tag, v), out| {
                        write_string(out, &String::from_utf8_lossy(&tag[..]));
                        if **v != 1 {
                            write!(out, " {v}").unwrap();
                        }
                    },
                );
            }),
        ),
        (
            L::FontSynthesisWeight,
            Word(|s| if s.font_synthesis_weight { "auto" } else { "none" }),
        ),
        (L::FontSynthesisStyle, Word(|s| s.font_synthesis_style)),
        (
            L::FontSynthesisSmallCaps,
            Word(|s| if s.font_synthesis_small_caps { "auto" } else { "none" }),
        ),
        (
            L::FontSynthesisPosition,
            Word(|s| if s.font_synthesis_position { "auto" } else { "none" }),
        ),
        (L::FontVariantCaps, Word(|s| word(s.font_variant_caps))),
        (L::FontVariantNumeric, Words(font_variant_numeric, "normal")),
        (
            L::LineHeight,
            PxOr(
                |s| match s.line_height {
                    ComputedLineHeight::Normal => None,
                    _ => Some(s.line_height_px()),
                },
                "normal",
            ),
        ),
        (L::VerticalAlign, Own(vertical_align)),
        (
            L::LetterSpacing,
            PxOr(|s| Some(s.letter_spacing).filter(|v| *v != 0.), "normal"),
        ),
        (L::WordSpacing, Length(|s| s.word_spacing)),
        (L::Quotes, Own(quotes)),
        (L::Content, Images(content_items)),
        (
            L::ImageOrientation,
            Word(|s| if s.image_from_exif { "from-image" } else { "none" }),
        ),
        (L::CounterReset, Counters(|s| &s.counter_reset)),
        (L::CounterIncrement, Counters(|s| &s.counter_increment)),
        (L::CounterSet, Counters(|s| &s.counter_set)),
        (L::TextOrientation, Word(|s| word(s.text_orientation))),
        (L::WritingMode, Word(|s| word(s.writing_mode))),
        (L::UnicodeBidi, Word(|s| word(s.unicode_bidi))),
        (L::Direction, Word(|s| word(s.direction))),
        // Written from the declaration, so this is the initial value.
        (L::TextEmphasisStyle, Word(|_| "none")),
        (L::TextEmphasisColor, Color(|s| s.text_emphasis_color)),
        (L::TextEmphasisPosition, Words(emphasis_position, "auto")),
        (L::RubyPosition, Word(|s| if s.ruby_under { "under" } else { "over" })),
        (
            L::TextDecorationLine,
            Words(
                |s| {
                    let line = &s.text_decoration_line;
                    chosen([
                        (line.underline, "underline"),
                        (line.overline, "overline"),
                        (line.line_through, "line-through"),
                        (line.blink, "blink"),
                    ])
                },
                "none",
            ),
        ),
        (L::TextDecorationStyle, Word(|s| word(s.text_decoration_style))),
        (L::TextDecorationColor, Color(|s| s.text_decoration_color)),
        (L::TextDecorationThickness, Own(thickness)),
        (L::TextUnderlineOffset, LengthOr(|s| s.text_underline_offset, "auto")),
        (
            L::TextDecorationInset,
            Own(|s, out| {
                let inset = s.text_decoration_inset.as_deref();
                both(inset.copied().unwrap_or([ComputedLength::ZERO; 2]), out);
            }),
        ),
        (
            L::BoxDecorationBreak,
            Word(|s| if s.box_decoration_clone { "clone" } else { "slice" }),
        ),
        (L::TextDecorationSkipInk, Word(|_| "auto")),
        (
            L::TextDecorationSkipSpaces,
            Word(|s| match s.text_decoration_skip_spaces {
                SkipSpaces::None => "none",
                SkipSpaces::Start => "start",
                SkipSpaces::End => "end",
                SkipSpaces::Edges => "start end",
                SkipSpaces::All => "all",
            }),
        ),
        (L::TextUnderlinePosition, Word(underline_position)),
        (L::TextAlign, Word(|s| word(s.text_align))),
        (L::TextJustify, Word(|s| s.text_justify)),
        (L::TextAlignLast, Word(|s| s.text_align_last.map_or("auto", word))),
        (
            L::TextIndent,
            Own(|s, out| {
                length(s.text_indent.amount, out);
                if s.text_indent.hanging {
                    out.push_str(" hanging");
                }
                if s.text_indent.each_line {
                    out.push_str(" each-line");
                }
            }),
        ),
        (
            L::HangingPunctuation,
            Words(
                |s| {
                    let value = s.hanging_punctuation;
                    chosen([(value.first, "first"), (value.last, "last")])
                },
                "none",
            ),
        ),
        (
            L::TextWrapMode,
            Word(|s| if s.text_wrap_mode { "wrap" } else { "nowrap" }),
        ),
        (L::TextWrapStyle, Word(|_| "auto")),
        (
            L::TextFit,
            Own(|s, out| {
                let Some(fit) = s.text_fit else {
                    return out.push_str("none");
                };
                out.push_str(if fit.grow { "grow" } else { "shrink" });
                // The first of the words is what leaving them out means.
                if fit.lines != FitLines::Consistent {
                    write!(out, " {}", word(fit.lines)).unwrap();
                }
                if let Some(limit) = fit.limit {
                    out.push(' ');
                    number(f64::from(limit) * 100., out);
                    out.push('%');
                }
            }),
        ),
        (L::WhiteSpaceCollapse, Word(|s| word(s.white_space))),
        (
            L::WhiteSpaceTrim,
            Words(
                |s| {
                    let trim = s.white_space_trim;
                    chosen([
                        (trim.before, "discard-before"),
                        (trim.after, "discard-after"),
                        (trim.inner, "discard-inner"),
                    ])
                },
                "none",
            ),
        ),
        (
            L::TabSize,
            Own(|s, out| match s.tab_size {
                TabSize::Spaces(n) => number(n.into(), out),
                TabSize::Length(l) => px(l, out),
            }),
        ),
        (
            L::WrapInside,
            Word(|s| if s.avoid_wrap_inside { "avoid" } else { "auto" }),
        ),
        (L::LineBreak, Word(|s| word(s.line_break))),
        (L::TextTransform, Words(text_transform, "none")),
        (
            L::TextAutospace,
            Word(|s| match (s.text_autospace.alpha, s.text_autospace.numeric) {
                (false, false) => "no-autospace",
                (true, false) => "ideograph-alpha",
                (false, true) => "ideograph-numeric",
                (true, true) => "normal",
            }),
        ),
        (L::WordBreak, Word(|s| word(s.word_break))),
        (L::OverflowWrap, Word(|s| word(s.overflow_wrap))),
        (L::Hyphens, Word(|s| word(s.hyphens))),
        (
            L::HyphenateCharacter,
            TextOr(|s| s.hyphenate_character.as_deref(), "auto"),
        ),
        (
            L::HyphenateLimitChars,
            Own(|s, out| {
                let limits = s.hyphenate_limit_chars;
                let count = if limits[1] != limits[2] {
                    3
                } else if limits[1].is_some() {
                    2
                } else {
                    1
                };
                for (i, value) in limits[..count].iter().enumerate() {
                    if i != 0 {
                        out.push(' ');
                    }
                    match value {
                        None => out.push_str("auto"),
                        Some(n) => write!(out, "{n}").unwrap(),
                    }
                }
            }),
        ),
        (L::Visibility, Word(|s| word(s.visibility))),
        (L::ListStyleType, Word(|s| s.list_style_type.name())),
        (L::ListStylePosition, Word(|s| word(s.list_style_position))),
        (
            L::BackdropFilter,
            Own(|s, out| filters(&s.backdrop_filter.functions, out)),
        ),
        (L::WillChange, Word(|_| "auto")),
        (L::ClipPath, Own(clip_path)),
        (
            L::BorderShape,
            Own(|s, out| match &s.border_shape {
                None => out.push_str("none"),
                Some(border) => shape_in_box(&border.shape, border.geometry, GeometryBox::HalfBorderBox, out),
            }),
        ),
        (L::Clip, Own(clip)),
        (L::MixBlendMode, Word(|s| word(s.mix_blend_mode))),
        (L::Filter, Own(|s, out| filters(&s.filter, out))),
        (L::Opacity, Number(|s| s.opacity)),
        (L::Zoom, Number(|s| s.zoom)),
        (L::StrokeWidth, Length(|s| s.stroke_width)),
        (
            L::AnimationName,
            List(
                |s, out| {
                    let reserved = [
                        "none",
                        "default",
                        "initial",
                        "inherit",
                        "unset",
                        "revert",
                        "revert-layer",
                        "revert-rule",
                    ];
                    listed(&s.animation_name, out, |name, out| match name {
                        Some(name) if reserved.iter().any(|word| name.eq_ignore_ascii_case(word)) => {
                            write_string(out, name)
                        }
                        Some(name) => write_ident(out, name),
                        None => out.push_str("none"),
                    })
                },
                "none",
            ),
        ),
        (
            L::AnimationDuration,
            List(|s, out| times(&s.animation_duration, out), "0s"),
        ),
        (
            L::AnimationTimingFunction,
            List(|s, out| listed(&s.animation_timing_function, out, easing), "ease"),
        ),
        (
            L::AnimationIterationCount,
            List(
                |s, out| {
                    listed(&s.animation_iteration_count, out, |count, out| match count {
                        AnimationIterationCount::Infinite => out.push_str("infinite"),
                        AnimationIterationCount::Count(n) => number((*n).into(), out),
                    })
                },
                "1",
            ),
        ),
        (
            L::AnimationDirection,
            List(|s, out| words(&s.animation_direction, out), "normal"),
        ),
        (L::AnimationDelay, List(|s, out| times(&s.animation_delay, out), "0s")),
        (
            L::AnimationPlayState,
            List(|s, out| words(&s.animation_play_state, out), "running"),
        ),
        (
            L::AnimationFillMode,
            List(|s, out| words(&s.animation_fill_mode, out), "none"),
        ),
        (
            L::TransitionProperty,
            Own(|s, out| {
                listed(&s.transition_property, out, |value, out| match value {
                    TransitionProperty::All => out.push_str("all"),
                    TransitionProperty::None => out.push_str("none"),
                    TransitionProperty::Named(name) => write_ident(out, name),
                })
            }),
        ),
        (L::TransitionDuration, Times(|s| &s.transition_duration)),
        (L::TransitionTimingFunction, Easings(|s| &s.transition_timing_function)),
        (L::TransitionDelay, Times(|s| &s.transition_delay)),
    ]
};

impl Kind {
    fn write(&self, s: &Style, links: &Links<'_>, out: &mut String) {
        match self {
            Kind::Word(get) => out.push_str(get(s)),
            Kind::Color(get) => color(s.resolve_color(get(s)), out),
            Kind::ColorOr(get, word) => match get(s) {
                Some(value) => color(s.resolve_color(value), out),
                None => out.push_str(word),
            },
            Kind::Px(get) => px(get(s), out),
            Kind::PxOr(get, word) => match get(s) {
                Some(value) => px(value, out),
                None => out.push_str(word),
            },
            Kind::Number(get) => number(get(s).into(), out),
            Kind::IntegerOr(get, word) => match get(s) {
                Some(value) => write!(out, "{value}").unwrap(),
                None => out.push_str(word),
            },
            Kind::Length(get) => length(get(s), out),
            Kind::LengthOr(get, word) => length_or(get(s), word, out),
            Kind::MaxLength(get) => match get(s) {
                ComputedLengthOrNone::None => out.push_str("none"),
                ComputedLengthOrNone::Intrinsic(kind) => out.push_str(intrinsic(kind)),
                ComputedLengthOrNone::Length(value) => length(value, out),
            },
            Kind::Pair(get) => pair(get(s), out),
            Kind::Radius(get) => {
                let ComputedCornerRadius(x, y) = get(s);
                both([x, y], out);
            }
            Kind::Shadows(get, spread) => {
                let list = get(s);
                if list.is_empty() {
                    out.push_str("none");
                }
                listed(list, out, |layer, out| {
                    color(s.resolve_color(layer.color), out);
                    for value in [layer.x, layer.y, layer.blur] {
                        out.push(' ');
                        px(value, out);
                    }
                    if *spread {
                        out.push(' ');
                        px(layer.spread, out);
                    }
                    if layer.inset {
                        out.push_str(" inset");
                    }
                });
            }
            Kind::Times(get) => times(get(s), out),
            Kind::List(write, initial) => {
                let start = out.len();
                write(s, out);
                if out.len() == start {
                    out.push_str(initial);
                }
            }
            Kind::Easings(get) => listed(get(s), out, easing),
            Kind::GridLine(get) => grid_line(get(s), out),
            Kind::Counters(get) => {
                let list = get(s);
                if list.is_empty() {
                    out.push_str("none");
                }
                for (index, counter) in list.iter().enumerate() {
                    if index > 0 {
                        out.push(' ');
                    }
                    write_ident(out, &counter.name);
                    write!(out, " {}", counter.value).unwrap();
                }
            }
            Kind::Words(get, none) => {
                let words = get(s);
                out.push_str(if words.is_empty() { none } else { "" });
                out.push_str(&words.join(" "));
            }
            Kind::TextOr(get, word) => match get(s) {
                Some(text) => write_string(out, text),
                None => out.push_str(word),
            },
            Kind::Images(write) => write(s, links, out),
            Kind::Own(write) => write(s, out),
        }
    }
}

/// A track is never smaller than nothing, whatever its `calc()` comes to.
fn at_least_zero(values: &mut [ComponentValue]) {
    for v in values {
        match v {
            ComponentValue::Token(Token::Dimension { value, .. } | Token::Percentage(value)) => *value = value.max(0.),
            ComponentValue::Function { name, args } if ["minmax", "fit-content", "repeat"].contains(&name.as_str()) => {
                at_least_zero(args);
            }
            _ => {}
        }
    }
}

impl ComputedValues {
    /// Whether the lanes of a `grid-lanes` box are rows, and its items are stacked along the lines.
    pub fn lanes_are_rows(&self) -> bool {
        self.grid_lanes_direction.row.unwrap_or(
            (self.grid_rows.subgrid || !self.grid_rows.sizes.is_empty())
                && !self.grid_columns.subgrid
                && self.grid_columns.sizes.is_empty(),
        )
    }

    /// The computed value of a property as CSSOM serialises it. Colours are resolved to
    /// `rgb()` and lengths to px; percentages, `auto` and the like stay, as do the addresses
    /// in values other than images.
    pub fn text(&self, id: LonghandId, links: &Links<'_>) -> String {
        let id = self.physical_longhand(id);
        if let Some(value) = self.written.as_ref().and_then(|written| written.get(&id)) {
            return self.written_text(id, value);
        }
        let mut out = String::new();
        // The table is in the registry's order, which a test holds it to.
        KINDS[id.index()].1.write(self, links, &mut out);
        out
    }

    /// The property whose value supplies this longhand in the element's writing mode.
    pub fn physical_longhand(&self, id: LonghandId) -> LonghandId {
        crate::cascade::physical_id(id, self)
    }

    fn written_text(&self, id: LonghandId, value: &[ComponentValue]) -> String {
        let case = matches!(id, L::WillChange | L::ListStyleType);
        let mut value = settled(value, case, false);
        let ident = |value: &ComponentValue, word: &str| matches!(value, ComponentValue::Token(Token::Ident(name)) if name == word);
        match id {
            L::AlignContent | L::AlignItems | L::AlignSelf | L::JustifyContent | L::JustifyItems | L::JustifySelf => {
                value.retain(|v| !ident(v, "first"));
            }
            L::Contain => {
                let words = [
                    "none",
                    "strict",
                    "content",
                    "size",
                    "inline-size",
                    "layout",
                    "style",
                    "paint",
                ];
                let has = |word: &&str| value.iter().any(|v| ident(v, word));
                return words.into_iter().filter(has).collect::<Vec<_>>().join(" ");
            }
            L::AspectRatio => return ratio(&value),
            L::GridTemplateColumns | L::GridTemplateRows | L::GridAutoColumns | L::GridAutoRows => {
                at_least_zero(&mut value);
            }
            L::TextEmphasisStyle => {
                let shape = |v: &ComponentValue| !v.is_whitespace() && !ident(v, "open") && !ident(v, "filled");
                if !value.iter().any(shape) {
                    let shape = if self.writing_mode == WritingMode::HorizontalTb {
                        "circle"
                    } else {
                        "sesame"
                    };
                    let open = value.iter().any(|v| ident(v, "open"));
                    return format!("{}{shape}", if open { "open " } else { "" });
                }
                // `open` comes first, and `filled` goes without saying
                let open = value.iter().position(|v| ident(v, "open"));
                if let Some(at) = open {
                    let open = value.remove(at);
                    value.splice(0..0, [open, ComponentValue::Token(Token::Whitespace)]);
                }
                value.retain(|v| !ident(v, "filled"));
            }
            L::Scale => {
                for v in &mut value {
                    if let ComponentValue::Token(Token::Percentage(p)) = v {
                        *v = numeric(*p / 100.);
                    }
                }
            }
            _ => {}
        }
        let mut out = String::new();
        write_values(&mut out, &value, false);
        out
    }
}

/// `value` with every length in px, so that it means the same outside its element.
pub(crate) fn absolute(value: &Arc<[ComponentValue]>, cx: &LengthContext<'_>) -> Arc<[ComponentValue]> {
    fn relative(values: &[ComponentValue]) -> bool {
        values.iter().any(|v| match v {
            ComponentValue::Token(Token::Dimension { unit, .. }) => {
                LengthUnit::from_name(unit).is_some_and(|unit| unit != LengthUnit::Px)
            }
            ComponentValue::Token(_) => false,
            ComponentValue::Function { args: inside, .. } | ComponentValue::Block { contents: inside, .. } => {
                relative(inside)
            }
        })
    }
    fn change(values: &mut [ComponentValue], cx: &LengthContext<'_>) {
        for v in values {
            match v {
                ComponentValue::Token(Token::Dimension { value, unit, .. }) => {
                    if let Some(from) = LengthUnit::from_name(unit) {
                        let length = crate::values::Length {
                            value: *value as f32,
                            unit: from,
                        };
                        *value = length.to_px(cx).into();
                        *unit = "px".into();
                    }
                }
                ComponentValue::Token(_) => {}
                ComponentValue::Function { args: inside, .. } | ComponentValue::Block { contents: inside, .. } => {
                    change(inside, cx);
                }
            }
        }
    }
    if !relative(value) {
        return value.clone();
    }
    let mut value = value.to_vec();
    change(&mut value, cx);
    value.into()
}

/// [`absolute`] for a single function.
pub(crate) fn absolute_one(value: &Arc<ComponentValue>, cx: &LengthContext<'_>) -> Arc<ComponentValue> {
    let one = Arc::from([(**value).clone()]);
    let result = absolute(&one, cx);
    if Arc::ptr_eq(&one, &result) {
        value.clone()
    } else {
        Arc::new(result[0].clone())
    }
}

fn numeric(value: f64) -> ComponentValue {
    ComponentValue::Token(Token::Number {
        value: rounded(value),
        signed: false,
        integer: false,
    })
}

fn rounded(value: f64) -> f64 {
    let mut text = String::new();
    number(value, &mut text);
    text.parse().unwrap_or(value)
}

/// Component values whose lengths are in px, in the form computed values have: math done as far
/// as it goes, colours as `rgb()`, angles in degrees, keywords in lower case.
fn settled(values: &[ComponentValue], case: bool, colors: bool) -> Vec<ComponentValue> {
    let mut out = Vec::with_capacity(values.len());
    for v in values {
        let one = std::slice::from_ref(v);
        match v {
            ComponentValue::Token(Token::Ident(name)) => {
                if let Some(value) = named_color(name).filter(|_| colors) {
                    out.extend(parsed(|text| color(value, text)));
                } else if case {
                    out.push(v.clone());
                } else {
                    out.push(ComponentValue::Token(Token::Ident(name.to_ascii_lowercase())));
                }
            }
            ComponentValue::Token(Token::Hash { .. }) if colors => match ValueParser::new(one).color() {
                Some(Color::Rgba(value)) => out.extend(parsed(|text| color(value, text))),
                _ => out.push(v.clone()),
            },
            ComponentValue::Token(Token::Dimension { value, unit, .. }) => {
                let (value, unit) = match angle_unit(unit) {
                    Some(scale) => (value * scale, "deg".to_owned()),
                    None => (*value, unit.to_ascii_lowercase()),
                };
                out.push(ComponentValue::Token(Token::Dimension {
                    value: rounded(value),
                    unit,
                    integer: false,
                }));
            }
            // A length may leave its unit out at zero, inside functions that take no numbers there.
            ComponentValue::Token(Token::Number { value, .. }) => out.push(numeric(*value)),
            ComponentValue::Token(Token::Percentage(value)) => {
                out.push(ComponentValue::Token(Token::Percentage(rounded(*value))));
            }
            ComponentValue::Function { name, args } => {
                if let Some(value) = ValueParser::new(one).length_percentage() {
                    let metrics = FontUnitMetrics::default;
                    let value = value.compute(&LengthContext {
                        font_metrics: &metrics,
                        font_size: 0.,
                        root_font: Some(crate::values::RootFont::fallback(0.)),
                        line_height: crate::values::LineUnit::Px(0.),
                        viewport_width: 0.,
                        viewport_height: 0.,
                    });
                    out.extend(parsed(|text| length(value, text)));
                } else if let Some(Color::Rgba(value)) = ValueParser::new(one).color() {
                    out.extend(parsed(|text| color(value, text)));
                } else {
                    let name = name.to_ascii_lowercase();
                    let colors = colors || name.ends_with("-gradient") || name == "drop-shadow";
                    out.push(ComponentValue::Function {
                        args: settled(args, case, colors),
                        name,
                    });
                }
            }
            // The names of grid lines are the author's.
            ComponentValue::Block { kind, contents } => out.push(ComponentValue::Block {
                kind: *kind,
                contents: if *kind == BlockKind::Bracket {
                    contents.clone()
                } else {
                    settled(contents, case, colors)
                },
            }),
            ComponentValue::Token(_) => out.push(v.clone()),
        }
    }
    out
}

fn parsed(write: impl FnOnce(&mut String)) -> Vec<ComponentValue> {
    let mut text = String::new();
    write(&mut text);
    parse_component_values(&text)
}

/// `aspect-ratio`: `auto` first, and both numbers.
fn ratio(value: &[ComponentValue]) -> String {
    let mut input = ValueParser::new(value);
    let (mut auto, mut numbers) = (false, Vec::new());
    while let Some(v) = input.next_value() {
        match v {
            ComponentValue::Token(Token::Ident(_)) => auto = true,
            ComponentValue::Token(Token::Number { value, .. }) => numbers.push(*value),
            _ => {}
        }
    }
    let mut out = String::from(if auto { "auto" } else { "" });
    if let Some(&width) = numbers.first() {
        out.push_str(if auto { " " } else { "" });
        number(width, &mut out);
        out.push_str(" / ");
        number(*numbers.get(1).unwrap_or(&1.), &mut out);
    }
    out
}

/// A number: six significant digits, and not more than six decimals.
pub fn number(value: f64, out: &mut String) {
    if !value.is_finite() {
        out.push('0');
        return;
    }
    let magnitude = if value == 0. {
        0
    } else {
        value.abs().log10().floor() as i32
    };
    let decimals = (5 - magnitude).clamp(0, 6) as usize;
    let text = format!("{value:.decimals$}");
    let text = if decimals > 0 {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    out.push_str(if text == "-0" { "0" } else { text });
}

/// A length in px.
pub fn px(value: f32, out: &mut String) {
    number(value.into(), out);
    out.push_str("px");
}

pub fn color(Rgba { r, g, b, a }: Rgba, out: &mut String) {
    if a == 255 {
        write!(out, "rgb({r}, {g}, {b})").unwrap();
        return;
    }
    // Two decimals when they give the same alpha again (CSS Color 4 §15.1), otherwise three.
    let alpha = f64::from(a) / 255.;
    let two = (alpha * 100.).round() / 100.;
    let alpha = if (two * 255.).round() == f64::from(a) {
        two
    } else {
        (alpha * 1000.).round() / 1000.
    };
    write!(out, "rgba({r}, {g}, {b}, {alpha})").unwrap();
}

/// `none`, `matrix()`, or `matrix3d()` for one that is not flat.
pub fn matrix(m: Option<[[f64; 4]; 4]>, out: &mut String) {
    let Some(m) = m else {
        out.push_str("none");
        return;
    };
    let flat = m[2] == [0., 0., 1., 0.] && m[3] == [0., 0., 0., 1.] && [m[0][2], m[1][2]] == [0., 0.];
    let values: Vec<f64> = if flat {
        out.push_str("matrix(");
        [0, 1, 3].iter().flat_map(|&c| [m[0][c], m[1][c]]).collect()
    } else {
        out.push_str("matrix3d(");
        (0..16).map(|i| m[i % 4][i / 4]).collect()
    };
    listed(&values, out, |value, out| number(*value, out));
    out.push(')');
}

fn length(value: ComputedLength, out: &mut String) {
    let percentage = |p: f32, out: &mut String| {
        number(f64::from(p) * 100., out);
        out.push('%');
    };
    match value {
        ComputedLength::Px(value) => px(value, out),
        ComputedLength::Percent(p) => percentage(p, out),
        ComputedLength::Calc { px: 0., percent, .. } => percentage(percent, out),
        ComputedLength::Calc { px: value, percent, .. } => {
            out.push_str("calc(");
            percentage(percent, out);
            out.push_str(if value < 0. { " - " } else { " + " });
            px(value.abs(), out);
            out.push(')');
        }
        ComputedLength::PercentageComparison(comparison, _) => {
            if let Some((kind, terms)) = comparison.mixed_terms() {
                let terms: Vec<String> = terms
                    .into_iter()
                    .map(|(value, percent)| {
                        let mut term = String::new();
                        if percent == 0. {
                            px(value, &mut term);
                            return term;
                        }
                        percentage(percent, &mut term);
                        if value != 0. {
                            term.push_str(if value < 0. { " - " } else { " + " });
                            px(value.abs(), &mut term);
                        }
                        term
                    })
                    .collect();
                out.push_str(&match kind {
                    MixedKind::Min => format!("min({})", terms.join(", ")),
                    MixedKind::Max => format!("max({})", terms.join(", ")),
                    MixedKind::Clamp => format!("clamp({})", terms.join(", ")),
                    MixedKind::MinOfMax => format!("min({}, max({}))", terms[0], terms[1..].join(", ")),
                });
                return;
            }
            let (a, b) = comparison.coefficients();
            if a == b {
                percentage(a, out);
                return;
            }
            // Against a positive basis `min()` is the smaller percentage, and the first one here.
            out.push_str(if a < b { "min(" } else { "max(" });
            percentage(a, out);
            out.push_str(", ");
            percentage(b, out);
            out.push(')');
        }
    }
}

fn intrinsic(kind: IntrinsicWidth) -> &'static str {
    match kind {
        IntrinsicWidth::MinContent => "min-content",
        IntrinsicWidth::MaxContent => "max-content",
        IntrinsicWidth::FitContent => "fit-content",
    }
}

fn length_or(value: ComputedLengthOrAuto, word: &str, out: &mut String) {
    match value {
        ComputedLengthOrAuto::Auto | ComputedLengthOrAuto::AutoMin(_) => out.push_str(word),
        ComputedLengthOrAuto::Intrinsic(kind) => out.push_str(intrinsic(kind)),
        ComputedLengthOrAuto::Length(value) => length(value, out),
        ComputedLengthOrAuto::FitContent(value) => within("fit-content", value, out),
        ComputedLengthOrAuto::Stretch(value) => within("stretch", value, out),
    }
}

fn within(function: &str, value: ComputedLength, out: &mut String) {
    out.push_str(function);
    out.push('(');
    length(value, out);
    out.push(')');
}

fn pair([x, y]: [ComputedLength; 2], out: &mut String) {
    length(x, out);
    out.push(' ');
    length(y, out);
}

/// Two lengths, or one that stands for both.
fn both(value: [ComputedLength; 2], out: &mut String) {
    if value[0] == value[1] {
        length(value[0], out);
    } else {
        pair(value, out);
    }
}

/// Times in milliseconds.
fn times(values: &[f32], out: &mut String) {
    listed(values, out, |ms, out| {
        number(f64::from(*ms) / 1000., out);
        out.push('s');
    });
}

fn words<T: Keyword>(values: &[T], out: &mut String) {
    listed(values, out, |value, out| out.push_str(value.word()));
}

fn listed<T>(values: &[T], out: &mut String, one: impl Fn(&T, &mut String)) {
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        one(value, out);
    }
}

fn layers<T>(value: &Layers<T>, out: &mut String, one: impl Fn(&T, &mut String)) {
    listed(&value.0, out, one);
}

fn image(index: usize, links: &Links<'_>, out: &mut String) {
    match (links.image)(index) {
        Some(url) => {
            out.push_str("url(");
            write_string(out, &url);
            out.push(')');
        }
        None => out.push_str("none"),
    }
}

fn image_layers(images: &BackgroundLayers, links: &Links<'_>, out: &mut String) {
    layers(images, out, |layer, out| {
        let gradient = match layer {
            Some(BackgroundSource::Image(index, _)) => return image(*index, links, out),
            Some(BackgroundSource::Fallbacks { slots, .. }) => {
                if let Some(&index) = slots.first() {
                    return image(index, links, out);
                }
                return out.push_str("none");
            }
            Some(BackgroundSource::Gradient(gradient)) => &gradient.written,
            Some(BackgroundSource::ContextGradient(value)) => value,
            None => return out.push_str("none"),
        };
        write_values(out, &settled(std::slice::from_ref(&**gradient), false, false), false);
    });
}

fn background_size(size: &BackgroundSize<ComputedLengthOrAuto>, out: &mut String) {
    match size {
        BackgroundSize::Contain => out.push_str("contain"),
        BackgroundSize::Cover => out.push_str("cover"),
        BackgroundSize::Explicit([ComputedLengthOrAuto::Auto, ComputedLengthOrAuto::Auto]) => out.push_str("auto"),
        BackgroundSize::Explicit([x, y]) => {
            length_or(*x, "auto", out);
            out.push(' ');
            length_or(*y, "auto", out);
        }
    }
}

fn background_repeat(repeat: &BackgroundRepeat, out: &mut String) {
    let name = |mode| match mode {
        RepeatMode::Repeat => "repeat",
        RepeatMode::NoRepeat => "no-repeat",
        RepeatMode::Round => "round",
        RepeatMode::Space => "space",
    };
    match (repeat.x, repeat.y) {
        (RepeatMode::Repeat, RepeatMode::NoRepeat) => out.push_str("repeat-x"),
        (RepeatMode::NoRepeat, RepeatMode::Repeat) => out.push_str("repeat-y"),
        (x, y) if x == y => out.push_str(name(x)),
        (x, y) => write!(out, "{} {}", name(x), name(y)).unwrap(),
    }
}

fn cursor(s: &Style, out: &mut String) {
    listed(&s.cursor, out, |value, out| match value {
        CursorValue::Keyword(cursor) => out.push_str(word(*cursor)),
        CursorValue::Url(url) => {
            out.push_str("url(");
            write_string(out, url);
            out.push(')');
        }
    });
}

fn pointer_events(s: &Style) -> &'static str {
    match s.pointer_events {
        PointerEvents::Auto => "auto",
        PointerEvents::None => "none",
        PointerEvents::Visible => "visible",
        PointerEvents::VisiblePainted => "visiblepainted",
        PointerEvents::VisibleFill => "visiblefill",
        PointerEvents::VisibleStroke => "visiblestroke",
        PointerEvents::Painted => "painted",
        PointerEvents::Fill => "fill",
        PointerEvents::Stroke => "stroke",
        PointerEvents::All => "all",
    }
}

fn overflow_clip_margin(s: &Style, out: &mut String) {
    let OverflowClipMargin { edge, margin } = s.overflow_clip_margin;
    let edge = Some(edge).filter(|edge| *edge != VisualBox::PaddingBox);
    out.push_str(edge.map_or("", word));
    if edge.is_none() || margin != 0. {
        out.push_str(if edge.is_some() { " " } else { "" });
        px(margin, out);
    }
}

fn text_overflow(s: &Style, out: &mut String) {
    match &s.text_overflow {
        TextOverflow::Clip => out.push_str("clip"),
        TextOverflow::Ellipsis => out.push_str("ellipsis"),
        TextOverflow::String(text) => write_string(out, text),
    }
}

fn max_lines(s: &Style, out: &mut String) {
    let MaxLines { count, auto } = s.max_lines;
    match count {
        Some(count) => write!(out, "{count}{}", if auto { " auto" } else { "" }).unwrap(),
        None => out.push_str(if auto { "auto" } else { "none" }),
    }
}

fn block_ellipsis(s: &Style, out: &mut String) {
    match s.block_ellipsis.as_deref() {
        None => out.push_str("no-ellipsis"),
        Some("\u{2026}") => out.push_str("ellipsis"),
        Some(text) => write_string(out, text),
    }
}

fn grid_line(line: &GridLine, out: &mut String) {
    let named = |name: &Option<Arc<str>>, out: &mut String| {
        if let Some(name) = name {
            out.push(' ');
            write_ident(out, name);
        }
    };
    match line {
        GridLine::Auto => out.push_str("auto"),
        GridLine::Name(name) => write_ident(out, name),
        GridLine::Line(line, name) => {
            write!(out, "{line}").unwrap();
            named(name, out);
        }
        GridLine::Span(count, name) => {
            out.push_str("span");
            if *count != 1 || name.is_none() {
                write!(out, " {count}").unwrap();
            }
            named(name, out);
        }
    }
}

fn grid_areas(s: &Style, out: &mut String) {
    let areas = &s.grid_areas;
    if areas.rows == 0 {
        out.push_str("none");
    }
    for row in 0..areas.rows {
        let cells: Vec<&str> = (0..areas.columns)
            .map(|column| {
                let area = areas.bounds.iter();
                let mut area = area.filter(|a| a.rows.contains(&row) && a.columns.contains(&column));
                area.next().map_or(".", |area| area.name.as_str())
            })
            .collect();
        out.push_str(if row > 0 { " " } else { "" });
        write_string(out, &cells.join(" "));
    }
}

fn grid_lanes_direction(s: &Style) -> Vec<&'static str> {
    let direction = s.grid_lanes_direction;
    chosen([
        (direction.row == Some(true), "row"),
        (direction.row == Some(false), "column"),
        (direction.fill_reverse, "fill-reverse"),
        (direction.track_reverse, "track-reverse"),
    ])
}

fn fit_tolerance(s: &Style, out: &mut String) {
    match s.fit_tolerance {
        FitTolerance::Normal => out.push_str("normal"),
        FitTolerance::Infinite => out.push_str("infinite"),
        FitTolerance::Length(value) => length(value, out),
    }
}

/// Without a declaration: `auto`, or a ratio that a presentational hint gave.
fn aspect_ratio(s: &Style, out: &mut String) {
    match s.aspect_ratio {
        None => out.push_str("auto"),
        Some(PreferredRatio { ratio, auto }) => {
            out.push_str(if auto { "auto " } else { "" });
            number(ratio.into(), out);
            out.push_str(" / 1");
        }
    }
}

fn flex_wrap(s: &Style) -> &'static str {
    match s.flex_wrap {
        FlexWrap::Nowrap => "nowrap",
        FlexWrap::Wrap => "wrap",
        FlexWrap::WrapReverse => "wrap-reverse",
        FlexWrap::Balance => "balance",
        FlexWrap::BalanceReverse => "wrap-reverse balance",
    }
}

fn border_spacing(s: &Style, out: &mut String) {
    both(s.border_spacing.map(ComputedLength::Px), out);
}

fn color_scheme(s: &Style, out: &mut String) {
    let cs = s.color_scheme;
    if !cs.light && !cs.dark {
        out.push_str("normal");
        return;
    }
    if cs.light {
        out.push_str("light");
        if cs.dark {
            out.push_str(" dark");
        }
    } else if cs.dark {
        out.push_str("dark");
    }
    if cs.only {
        out.push_str(" only");
    }
}

fn font_family(family: &FontFamily, out: &mut String) {
    match family {
        FontFamily::Generic(generic) => out.push_str(match generic {
            GenericFamily::Serif => "serif",
            GenericFamily::SansSerif => "sans-serif",
            GenericFamily::Monospace => "monospace",
            GenericFamily::Cursive => "cursive",
            GenericFamily::Fantasy => "fantasy",
            GenericFamily::SystemUi => "system-ui",
        }),
        FontFamily::Named(name) => {
            // Without quotes when that names the same font, not a generic one or a keyword.
            let mut same = false;
            if name.split(' ').all(|word| !word.is_empty() && word.is_ascii()) {
                let values = parse_component_values(name);
                let mut input = ValueParser::new(&values);
                same = parse_font_family(&mut input).is_some_and(|list| list == [family.clone()]);
            }
            if same {
                out.push_str(name);
            } else {
                write_string(out, name);
            }
        }
    }
}

fn font_palette(p: &FontPalette, out: &mut String) {
    match p {
        FontPalette::Name(n) => write_ident(out, n),
        FontPalette::Mix(m) => {
            out.push_str("palette-mix(in srgb, ");
            font_palette(&m.left, out);
            out.push(' ');
            number(f64::from(m.weights[0]), out);
            out.push_str("%, ");
            font_palette(&m.right, out);
            out.push(' ');
            number(f64::from(m.weights[1]), out);
            out.push('%');
            out.push(')');
        }
    }
}

fn font_size_adjust(s: &Style, out: &mut String) {
    use FontSizeAdjust as F;
    use FontSizeAdjustMetric as M;
    let (metric, ratio) = match s.font_size_adjust {
        F::None => return out.push_str("none"),
        F::ExHeight(n) => (M::ExHeight, Some(n)),
        F::CapHeight(n) => (M::CapHeight, Some(n)),
        F::ChWidth(n) => (M::ChWidth, Some(n)),
        F::IcWidth(n) => (M::IcWidth, Some(n)),
        F::IcHeight(n) => (M::IcHeight, Some(n)),
        F::FromFont(metric) | F::FromFontInherited(metric) => (metric, None),
    };
    out.push_str(match metric {
        M::ExHeight => "",
        M::CapHeight => "cap-height ",
        M::ChWidth => "ch-width ",
        M::IcWidth => "ic-width ",
        M::IcHeight => "ic-height ",
    });
    match ratio {
        Some(ratio) => number(ratio.into(), out),
        None => out.push_str("from-font"),
    }
}

fn font_variation_settings(s: &Style, out: &mut String) {
    let settings: Vec<_> = s.font_variation_settings.iter().collect();
    if settings.is_empty() {
        out.push_str("normal");
    }
    listed(&settings, out, |(tag, value), out| {
        write_string(out, &String::from_utf8_lossy(&tag[..]));
        out.push(' ');
        number(f64::from(**value), out);
    });
}

fn font_variant_numeric(s: &Style) -> Vec<&'static str> {
    let v = s.font_variant_numeric;
    chosen([
        (v.figure == Some(NumericFigure::LiningNums), "lining-nums"),
        (v.figure == Some(NumericFigure::OldstyleNums), "oldstyle-nums"),
        (v.spacing == Some(NumericSpacing::ProportionalNums), "proportional-nums"),
        (v.spacing == Some(NumericSpacing::TabularNums), "tabular-nums"),
        (
            v.fraction == Some(NumericFraction::DiagonalFractions),
            "diagonal-fractions",
        ),
        (
            v.fraction == Some(NumericFraction::StackedFractions),
            "stacked-fractions",
        ),
        (v.ordinal, "ordinal"),
        (v.slashed_zero, "slashed-zero"),
    ])
}

fn vertical_align(s: &Style, out: &mut String) {
    out.push_str(match s.vertical_align {
        VerticalAlign::Baseline => "baseline",
        VerticalAlign::Sub => "sub",
        VerticalAlign::Super => "super",
        VerticalAlign::Top => "top",
        VerticalAlign::TextTop => "text-top",
        VerticalAlign::Middle => "middle",
        VerticalAlign::Bottom => "bottom",
        VerticalAlign::TextBottom => "text-bottom",
        VerticalAlign::Length(value) => return length(value, out),
    });
}

fn quotes(s: &Style, out: &mut String) {
    if Arc::ptr_eq(&s.quotes, &auto_quotes()) {
        out.push_str("auto");
    } else if s.quotes.is_empty() {
        out.push_str("none");
    }
    let pairs = out.is_empty().then_some(&s.quotes);
    for (index, text) in pairs
        .into_iter()
        .flat_map(|q| q.iter())
        .flat_map(|(a, b)| [a, b])
        .enumerate()
    {
        out.push_str(if index > 0 { " " } else { "" });
        write_string(out, text);
    }
}

fn content_items(s: &Style, links: &Links<'_>, out: &mut String) {
    let items = match &s.content {
        None => return out.push_str("normal"),
        Some(Content::Text(text)) => return write_string(out, text),
        Some(Content::Image((slots, _))) => {
            return match slots.first() {
                Some(&index) => image(index, links, out),
                None => out.push_str("none"),
            };
        }
        Some(Content::Items(items)) => items,
    };
    for (index, item) in items.iter().enumerate() {
        out.push_str(if index > 0 { " " } else { "" });
        match item {
            ContentItem::Text(text) => write_string(out, text),
            ContentItem::Attr(name, fallback) => {
                out.push_str("attr(");
                write_ident(out, name);
                if let Some(text) = fallback {
                    out.push_str(", ");
                    write_string(out, text);
                }
                out.push(')');
            }
            ContentItem::Counter(counter) => {
                out.push_str(if counter.separator.is_some() {
                    "counters("
                } else {
                    "counter("
                });
                write_ident(out, &counter.name);
                if let Some(separator) = &counter.separator {
                    out.push_str(", ");
                    write_string(out, separator);
                }
                if counter.style != ListStyleType::Decimal {
                    write!(out, ", {}", counter.style.name()).unwrap();
                }
                out.push(')');
            }
            ContentItem::OpenQuote => out.push_str("open-quote"),
            ContentItem::CloseQuote => out.push_str("close-quote"),
            ContentItem::NoOpenQuote => out.push_str("no-open-quote"),
            ContentItem::NoCloseQuote => out.push_str("no-close-quote"),
        }
    }
}

fn emphasis_position(s: &Style) -> Vec<&'static str> {
    match s.text_emphasis_position {
        EmphasisPosition::Auto => Vec::new(),
        EmphasisPosition::Explicit { under, left } => chosen([(under, "under"), (!under, "over"), (left, "left")]),
    }
}

fn thickness(s: &Style, out: &mut String) {
    match s.text_decoration_thickness {
        DecorationThickness::Auto => out.push_str("auto"),
        DecorationThickness::FromFont => out.push_str("from-font"),
        DecorationThickness::Length(value) => length(value, out),
    }
}

fn underline_position(s: &Style) -> &'static str {
    match s.text_underline_position {
        UnderlinePosition::Auto => "auto",
        UnderlinePosition::FromFont => "from-font",
        UnderlinePosition::FromFontLeft => "from-font left",
        UnderlinePosition::FromFontRight => "from-font right",
        UnderlinePosition::Under => "under",
        UnderlinePosition::Left => "left",
        UnderlinePosition::Right => "right",
        UnderlinePosition::UnderLeft => "under left",
        UnderlinePosition::UnderRight => "under right",
    }
}

fn text_transform(s: &Style) -> Vec<&'static str> {
    let v = s.text_transform;
    chosen([
        (v.case == TextCase::MathAuto, "math-auto"),
        (v.case == TextCase::Capitalize, "capitalize"),
        (v.case == TextCase::Uppercase, "uppercase"),
        (v.case == TextCase::Lowercase, "lowercase"),
        (v.full_width, "full-width"),
        (v.full_size_kana, "full-size-kana"),
    ])
}

fn object_view_box(s: &Style, out: &mut String) {
    let write = |name: &str, edges: &[ComputedLength], out: &mut String| {
        out.push_str(name);
        out.push('(');
        for (i, value) in edges.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            length(*value, out);
        }
        out.push(')');
    };
    match s.object_view_box {
        ObjectViewBox::None => out.push_str("none"),
        ObjectViewBox::Inset(edges) => write("inset", &edges, out),
        ObjectViewBox::Xywh(edges) => write("xywh", &edges, out),
        ObjectViewBox::Rect(edges) => {
            out.push_str("rect(");
            for (i, edge) in edges.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                match edge {
                    Some(value) => length(*value, out),
                    None => out.push_str("auto"),
                }
            }
            out.push(')');
        }
    }
}

fn clip(s: &Style, out: &mut String) {
    let Some(edges) = &s.clip else {
        return out.push_str("auto");
    };
    out.push_str("rect(");
    listed(edges, out, |edge, out| match edge {
        Some(value) => px(*value, out),
        None => out.push_str("auto"),
    });
    out.push(')');
}

fn clip_path(s: &Style, out: &mut String) {
    match &s.clip_path {
        ClipPath::None => out.push_str("none"),
        ClipPath::Clip { geometry, shape } => {
            if let Some(shape) = shape {
                shape_in_box(shape, *geometry, GeometryBox::BorderBox, out);
            } else {
                out.push_str(geometry.word());
            }
        }
    }
}

/// A shape and its reference box, unless that is the one meant without a word.
fn shape_in_box(shape: &BasicShape, geometry: GeometryBox, usual: GeometryBox, out: &mut String) {
    write_clip_shape(shape, out);
    if geometry != usual {
        out.push(' ');
        out.push_str(geometry.word());
    }
}

fn write_clip_shape(shape: &BasicShape, out: &mut String) {
    let lengths = |values: &[ComputedLength], out: &mut String| {
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            length(*value, out);
        }
    };
    // four sides or corners, without those that the ones before them give
    let four = |v: &[ComputedLength; 4], out: &mut String| {
        let n = if v[3] != v[1] {
            4
        } else if v[2] != v[0] {
            3
        } else if v[1] != v[0] {
            2
        } else {
            1
        };
        lengths(&v[..n], out);
    };
    let radius = |r: ShapeRadius, out: &mut String| match r {
        ShapeRadius::ClosestSide => out.push_str("closest-side"),
        ShapeRadius::FarthestSide => out.push_str("farthest-side"),
        ShapeRadius::Length(v) => length(v, out),
    };
    match shape {
        BasicShape::Inset { edges, round } => {
            out.push_str("inset(");
            four(edges, out);
            if let Some(corners) = round {
                let horiz = [corners[0][0], corners[1][0], corners[2][0], corners[3][0]];
                let vert = [corners[0][1], corners[1][1], corners[2][1], corners[3][1]];
                out.push_str(" round ");
                four(&horiz, out);
                if horiz != vert {
                    out.push_str(" / ");
                    four(&vert, out);
                }
            }
            out.push(')');
        }
        BasicShape::Circle { radius: r, position } => {
            out.push_str("circle(");
            // css-shapes-1 §3.3: what is left out by default is left out here too
            if *r != ShapeRadius::ClosestSide {
                radius(*r, out);
                out.push(' ');
            }
            out.push_str("at ");
            lengths(position, out);
            out.push(')');
        }
        BasicShape::Ellipse { rx, ry, position } => {
            out.push_str("ellipse(");
            if (*rx, *ry) != (ShapeRadius::ClosestSide, ShapeRadius::ClosestSide) {
                radius(*rx, out);
                out.push(' ');
                radius(*ry, out);
                out.push(' ');
            }
            out.push_str("at ");
            lengths(position, out);
            out.push(')');
        }
        BasicShape::Polygon { fill, points } => {
            out.push_str("polygon(");
            if *fill == FillRule::EvenOdd {
                out.push_str("evenodd, ");
            }
            for (i, [x, y]) in points.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                length(*x, out);
                out.push(' ');
                length(*y, out);
            }
            out.push(')');
        }
    }
}

/// Filters other than `blur()` and `drop-shadow()`: a list with one of those is written from its
/// declaration.
fn filters(list: &[FilterFunction], out: &mut String) {
    if list.is_empty() {
        out.push_str("none");
    }
    let mut first = true;
    for filter in list {
        let (name, amount, unit) = match *filter {
            FilterFunction::Opacity(n) => ("opacity", n, ""),
            FilterFunction::Brightness(n) => ("brightness", n, ""),
            FilterFunction::Contrast(n) => ("contrast", n, ""),
            FilterFunction::Grayscale(n) => ("grayscale", n, ""),
            FilterFunction::Invert(n) => ("invert", n, ""),
            FilterFunction::Saturate(n) => ("saturate", n, ""),
            FilterFunction::Sepia(n) => ("sepia", n, ""),
            FilterFunction::HueRotate(n) => ("hue-rotate", n, "deg"),
            FilterFunction::ComponentTransfer(_) | FilterFunction::Blur | FilterFunction::DropShadow => continue,
        };
        out.push_str(if first { "" } else { " " });
        first = false;
        write!(out, "{name}(").unwrap();
        number(amount.into(), out);
        write!(out, "{unit})").unwrap();
    }
}

const EASING_WORDS: [&str; 7] = [
    "linear",
    "ease",
    "ease-in",
    "ease-out",
    "ease-in-out",
    "step-start",
    "step-end",
];

fn easing(function: &AnimationTimingFunction, out: &mut String) {
    use AnimationTimingFunction as T;
    out.push_str(match *function {
        T::Linear => "linear",
        T::Ease => "ease",
        T::EaseIn => "ease-in",
        T::EaseOut => "ease-out",
        T::EaseInOut => "ease-in-out",
        T::StepStart => "steps(1, start)",
        T::StepEnd => "steps(1)",
        T::Steps { count, position } => {
            let position = match position {
                StepPosition::Start => ", start",
                StepPosition::End => "",
                StepPosition::None => ", jump-none",
                StepPosition::Both => ", jump-both",
            };
            return write!(out, "steps({count}{position})").unwrap();
        }
        T::Points(ref points) => {
            out.push_str("linear(");
            listed(points, out, |(input, output), out| {
                number(f64::from(*output), out);
                out.push(' ');
                number(f64::from(*input) * 100., out);
                out.push('%');
            });
            return out.push(')');
        }
        T::CubicBezier { x1, y1, x2, y2 } => {
            out.push_str("cubic-bezier(");
            listed(&[x1, y1, x2, y2], out, |n, out| number(f64::from(*n), out));
            return out.push(')');
        }
    });
}

/// What can be asked for by name: a property, or all that a shorthand stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Named {
    Longhand(LonghandId),
    Shorthand(ShorthandId),
    /// A custom property, with its dashes.
    Custom(String),
}

impl Named {
    pub fn new(name: &str) -> Option<Named> {
        if name.starts_with("--") {
            return Some(Named::Custom(name.to_owned()));
        }
        let name = name.to_ascii_lowercase();
        let name = canonical_name(&name);
        LonghandId::from_name(name)
            .map(Named::Longhand)
            .or_else(|| ShorthandId::from_name(name).map(Named::Shorthand))
    }
}

/// The value of a custom property as text.
pub fn custom(value: &[ComponentValue]) -> String {
    let start = value.iter().take_while(|v| v.is_whitespace()).count();
    let end = value
        .iter()
        .rposition(|v| !v.is_whitespace())
        .map_or(start, |at| at + 1);
    let mut out = String::new();
    write_values(&mut out, &value[start..end], true);
    out
}

/// A shorthand's computed value from those of its longhands, or nothing when no value of the
/// shorthand gives them.
pub fn shorthand(id: ShorthandId, get: &dyn Fn(LonghandId) -> String) -> String {
    joined(id, get, false)
}

/// As [`shorthand`] for specified values (`said`), which leaves out what a declaration can leave out.
fn joined(id: ShorthandId, get: &dyn Fn(LonghandId) -> String, said: bool) -> String {
    use ShorthandId as S;
    let values: Vec<String> = match id {
        // What CSS-wide keyword would give every property its value is not known here.
        S::All => return String::new(),
        _ => id.longhands().iter().map(|&id| get(id)).collect(),
    };
    if values.iter().any(String::is_empty) {
        return String::new();
    }
    let v: Vec<&str> = values.iter().map(String::as_str).collect();
    // The parts that are not at their initial value, or the word.
    let differing = |initial: &[&str], none: &str| {
        let parts: Vec<&str> = v.iter().zip(initial).filter(|(v, i)| v != i).map(|(v, _)| *v).collect();
        if parts.is_empty() {
            none.to_owned()
        } else {
            parts.join(" ")
        }
    };
    match id {
        S::All => String::new(),
        S::Margin | S::Padding | S::Inset | S::BorderWidth | S::BorderStyle | S::BorderColor => four(&v),
        S::Gap
        | S::PlaceContent
        | S::PlaceItems
        | S::PlaceSelf
        | S::BorderInlineWidth
        | S::BorderInlineStyle
        | S::BorderInlineColor
        | S::BorderBlockWidth
        | S::BorderBlockStyle
        | S::BorderBlockColor
        | S::MarginInline
        | S::MarginBlock
        | S::Overflow
        | S::OverscrollBehavior
        | S::ContainIntrinsicSize => {
            if v[0] == v[1] {
                values[0].clone()
            } else {
                values.join(" ")
            }
        }
        S::BorderInlineStart
        | S::BorderInlineEnd
        | S::BorderBlockStart
        | S::BorderBlockEnd
        | S::BorderTop
        | S::BorderRight
        | S::BorderBottom
        | S::BorderLeft
            if said =>
        {
            differing(&["medium", "none", "currentcolor"], "medium")
        }
        S::BorderInlineStart
        | S::BorderInlineEnd
        | S::BorderBlockStart
        | S::BorderBlockEnd
        | S::BorderTop
        | S::BorderRight
        | S::BorderBottom
        | S::BorderLeft => values.join(" "),
        S::Outline if said => {
            let parts = [(v[2], "auto"), (v[1], "none"), (v[0], "medium")];
            let mut parts: Vec<_> = parts
                .into_iter()
                .filter(|(v, initial)| v != initial)
                .map(|(v, _)| v)
                .collect();
            // On its own `auto` is the style, and beside a style it is the colour.
            if parts.is_empty() {
                parts.push("none");
            }
            parts.join(" ")
        }
        S::Outline => format!("{} {} {}", v[2], v[1], v[0]),
        S::Border | S::BorderInline | S::BorderBlock => {
            let n = v.len() / 3;
            let same = |side: &[&str]| side.iter().all(|value| *value == side[0]);
            if !v.chunks_exact(n).all(same) {
                return String::new();
            }
            if said {
                let side = [
                    ShorthandId::BorderTop.longhands()[0],
                    L::BorderTopStyle,
                    L::BorderTopColor,
                ];
                return joined(
                    S::BorderTop,
                    &|id| v[n * side.iter().position(|&s| s == id).unwrap_or(0)].into(),
                    true,
                );
            }
            format!("{} {} {}", v[0], v[n], v[2 * n])
        }
        S::BorderRadius => {
            let corners: Vec<_> = v.iter().map(|value| split(value)).collect();
            let x: Vec<&str> = corners.iter().map(|c| c.0).collect();
            let y: Vec<&str> = corners.iter().map(|c| c.1).collect();
            if x == y {
                four(&x)
            } else {
                format!("{} / {}", four(&x), four(&y))
            }
        }
        S::FlexFlow => differing(&["row", "nowrap"], "row"),
        S::Columns if v[2] != "auto" => format!("{} / {}", differing(&["auto", "auto"], "auto"), v[2]),
        S::Columns => differing(&["auto", "auto"], "auto"),
        S::ColumnRule | S::RowRule => differing(&["medium", "none", "currentcolor"], "medium"),
        S::Rule if v[..3] == v[3..] => differing(&["medium", "none", "currentcolor"], "medium"),
        S::Rule => String::new(),
        S::GridRow | S::GridColumn | S::GridArea => grid_lines(&v),
        S::GridTemplate => grid_template(&v[..3]),
        S::Grid => {
            if v[3..] == ["auto", "auto", "row"] {
                return grid_template(&v[..3]);
            }
            let (rows, columns, flow) = (v[0], v[1], v[5]);
            let dense = if flow.ends_with("dense") { " dense" } else { "" };
            let auto = |size: &str| {
                if size == "auto" {
                    String::new()
                } else {
                    format!(" {size}")
                }
            };
            match (v[2], flow.starts_with("column"), rows, columns, v[3], v[4]) {
                ("none", false, "none", _, size, "auto") => format!("auto-flow{dense}{} / {columns}", auto(size)),
                ("none", true, _, "none", "auto", size) => format!("{rows} / auto-flow{dense}{}", auto(size)),
                _ => String::new(),
            }
        }
        S::TextAlign => match (v[0], v[1]) {
            ("justify", "justify") => "justify-all".into(),
            ("match-parent", "match-parent") => "match-parent".into(),
            ("match-parent", _) => String::new(),
            (all, "auto") => all.into(),
            _ => String::new(),
        },
        S::TextWrap => differing(&["wrap", "auto"], "wrap"),
        S::WhiteSpace => {
            if v[2] != "none" {
                return String::new();
            }
            match (v[0], v[1]) {
                ("collapse", "wrap") => "normal".into(),
                ("preserve", "nowrap") => "pre".into(),
                ("preserve", "wrap") => "pre-wrap".into(),
                ("preserve-breaks", "wrap") => "pre-line".into(),
                _ => differing(&["collapse", "wrap", "none"], "normal"),
            }
        }
        S::LineClamp | S::WebkitLineClamp => match (v[0], v[1], v[2]) {
            ("none", "auto", _) => "none".into(),
            (lines, "-webkit-legacy", "ellipsis") if id == S::WebkitLineClamp => lines.into(),
            (lines, "collapse", marker) if id == S::LineClamp => {
                format!(
                    "{lines}{}",
                    if marker == "ellipsis" {
                        String::new()
                    } else {
                        format!(" {marker}")
                    }
                )
            }
            _ => String::new(),
        },
        S::TextEmphasis if said => differing(&["none", "currentcolor"], "none"),
        S::TextEmphasis => values.join(" "),
        S::TextDecoration if said => {
            // line, thickness, style, colour
            let parts = [(v[0], "none"), (v[3], "auto"), (v[1], "solid"), (v[2], "currentcolor")];
            let parts: Vec<_> = parts
                .into_iter()
                .filter(|(v, initial)| v != initial)
                .map(|(v, _)| v)
                .collect();
            if parts.is_empty() {
                "none".into()
            } else {
                parts.join(" ")
            }
        }
        S::TextDecoration => {
            let mut out = differing(&["none", "solid", "", "auto"], "");
            if v[0] == "none" {
                out = if out.is_empty() {
                    "none".into()
                } else {
                    format!("none {out}")
                };
            }
            out
        }
        S::FontVariant if v[2] == "none" && v.iter().any(|s| !matches!(*s, "normal" | "none")) => String::new(),
        S::FontVariant => differing(&["normal"; 7], "normal"),
        S::FontSynthesis => {
            if v.contains(&"oblique-only") {
                return String::new();
            }
            let words: Vec<_> = ["weight", "style", "small-caps", "position"]
                .into_iter()
                .zip(v.iter())
                .filter_map(|(k, &x)| (x == "auto").then_some(k))
                .collect();
            if words.is_empty() {
                "none".into()
            } else {
                words.join(" ")
            }
        }
        S::Font => {
            let [
                style,
                caps,
                numeric,
                weight,
                size,
                adjust,
                line,
                family,
                optical,
                variation,
                "normal",
                "normal",
                "normal",
                "normal",
                "normal",
                "normal",
                "auto",
                "normal",
            ] = v[..]
            else {
                return String::new();
            };
            if !matches!(caps, "normal" | "small-caps")
                || (numeric, adjust, optical, variation) != ("normal", "none", "auto", "normal")
            {
                return String::new();
            }
            let mut out = String::new();
            let regular = if said { "normal" } else { "400" };
            for (value, initial) in [(style, "normal"), (caps, "normal"), (weight, regular)] {
                if value != initial {
                    write!(out, "{value} ").unwrap();
                }
            }
            out.push_str(size);
            if line != "normal" {
                write!(out, " / {line}").unwrap();
            }
            write!(out, " {family}").unwrap();
            out
        }
        S::ListStyle if said => {
            let parts = [(v[1], "outside"), (v[2], "none"), (v[0], "disc")];
            let parts: Vec<_> = parts
                .into_iter()
                .filter(|(v, initial)| v != initial)
                .map(|(v, _)| v)
                .collect();
            if parts.is_empty() {
                "outside".into()
            } else {
                parts.join(" ")
            }
        }
        S::ListStyle => format!("{} {} {}", v[1], v[2], v[0]),
        S::Animation => {
            let lists: Vec<Vec<&str>> = v.iter().map(|value| commas(value)).collect();
            let count = lists[0].len();
            if lists.iter().any(|list| list.len() != count) {
                return String::new();
            }
            let layers = (0..count).map(|i| {
                let [name, duration, easing, iterations, direction, delay, state, fill] =
                    std::array::from_fn(|property| lists[property][i]);
                // The first time is the duration, so a delay needs it.
                let time = if delay == "0s" { "0s" } else { "" };
                let parts = [
                    (duration, time),
                    (easing, "ease"),
                    (delay, "0s"),
                    (iterations, "1"),
                    (direction, "normal"),
                    (fill, "none"),
                    (state, "running"),
                    (name, "none"),
                ];
                // A name that is also a word of another part comes after that part.
                let keyword = name.to_ascii_lowercase();
                let name = keyword.as_str();
                let taken = |part: usize| match part {
                    1 => EASING_WORDS.contains(&name),
                    3 => name == "infinite",
                    4 => AnimationDirection::WORDS.iter().any(|(word, _)| *word == name),
                    5 => AnimationFillMode::WORDS.iter().any(|(word, _)| *word == name) && name != "none",
                    6 => AnimationPlayState::WORDS.iter().any(|(word, _)| *word == name),
                    _ => false,
                };
                let parts: Vec<_> = parts
                    .into_iter()
                    .enumerate()
                    .filter(|(part, (v, initial))| !said || v != initial || taken(*part))
                    .map(|(_, (v, _))| v)
                    .collect();
                if parts.is_empty() {
                    "none".into()
                } else {
                    parts.join(" ")
                }
            });
            layers.collect::<Vec<_>>().join(", ")
        }
        S::Transition => {
            let lists: Vec<Vec<&str>> = v.iter().map(|value| commas(value)).collect();
            let count = lists[0].len();
            if lists.iter().any(|list| list.len() != count) {
                return String::new();
            }
            let layers = (0..count).map(|i| {
                let parts = [lists[0][i], lists[1][i], lists[2][i], lists[3][i]];
                if !said {
                    return parts.join(" ");
                }
                // The first time is the duration, so a delay needs it.
                let time = if parts[3] == "0s" { "0s" } else { "" };
                let initial = ["all", time, "ease", "0s"];
                let parts: Vec<_> = parts
                    .into_iter()
                    .zip(initial)
                    .filter(|(v, i)| v != i)
                    .map(|(v, _)| v)
                    .collect();
                if parts.is_empty() {
                    "all".into()
                } else {
                    parts.join(" ")
                }
            });
            layers.collect::<Vec<_>>().join(", ")
        }
        S::Background => {
            let lists: Vec<Vec<&str>> = v[1..].iter().map(|value| commas(value)).collect();
            let count = lists[0].len();
            if lists.iter().any(|list| list.len() != count) {
                return String::new();
            }
            let layers = (0..count).map(|i| {
                let [image, position, size, repeat, attachment, origin, clip] =
                    std::array::from_fn(|property| lists[property][i]);
                if said {
                    let color = if i + 1 == count { v[0] } else { "transparent" };
                    return background_layer([color, image, position, size, repeat, attachment, origin, clip]);
                }
                let color = if i + 1 == count {
                    format!("{} ", v[0])
                } else {
                    String::new()
                };
                format!("{color}{image} {repeat} {attachment} {position} / {size} {origin} {clip}")
            });
            layers.collect::<Vec<_>>().join(", ")
        }
        S::Flex => values.join(" "),
    }
}

/// A layer of `background` with only what is not at its initial value.
fn background_layer([color, image, position, size, repeat, attachment, origin, clip]: [&str; 8]) -> String {
    let mut parts = Vec::new();
    let mut part = |value: &str, initial: &str| {
        if value != initial {
            parts.push(value.to_owned());
        }
    };
    part(color, "transparent");
    part(image, "none");
    if size == "auto" {
        part(position, "0% 0%");
    } else {
        // A size can only follow a position.
        part(&format!("{position} / {size}"), "");
    }
    part(repeat, "repeat");
    part(attachment, "scroll");
    if (origin, clip) != ("padding-box", "border-box") {
        // One box stands for both.
        part(
            origin,
            if ["text", "border-area"].contains(&clip) {
                "padding-box"
            } else {
                ""
            },
        );
        part(clip, origin);
    }
    if parts.is_empty() {
        "none".into()
    } else {
        parts.join(" ")
    }
}

/// The values of four sides in as few parts as say the same.
fn four(v: &[&str]) -> String {
    let count = if v[1] != v[3] {
        4
    } else if v[0] != v[2] {
        3
    } else if v[0] != v[1] {
        2
    } else {
        1
    };
    v[..count].join(" ")
}

/// Two values apart by a space outside parentheses, or one that stands for both.
fn split(value: &str) -> (&str, &str) {
    let mut depth = 0;
    for (at, c) in value.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => return (&value[..at], &value[at + 1..]),
            _ => {}
        }
    }
    (value, value)
}

/// The parts of a list, at the commas outside parentheses and strings.
fn commas(value: &str) -> Vec<&str> {
    let (mut parts, mut start) = (Vec::new(), 0);
    let (mut depth, mut quoted, mut escaped) = (0, false, false);
    for (at, c) in value.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(value[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(value[start..].trim());
    parts
}

/// `grid-row`, `grid-column` and `grid-area`: a line at the end goes when leaving it out means
/// the same.
fn grid_lines(v: &[&str]) -> String {
    // A name stands for both edges, anything else leaves the other `auto`.
    let implied = |start: &str| {
        let name = matches!(
            parse_component_values(start).as_slice(),
            [ComponentValue::Token(Token::Ident(_))]
        );
        if name { start.to_owned() } else { "auto".to_owned() }
    };
    let mut count = v.len();
    while count > 1 {
        let from = match count {
            4 => 1,
            _ => 0,
        };
        if v[count - 1] != implied(v[from]) {
            break;
        }
        count -= 1;
    }
    v[..count].join(" / ")
}

/// `grid-template` from the rows, the columns and the areas.
fn grid_template(v: &[&str]) -> String {
    let (rows, columns, areas) = (v[0], v[1], v[2]);
    if areas == "none" {
        return if (rows, columns) == ("none", "none") {
            "none".into()
        } else {
            format!("{rows} / {columns}")
        };
    }
    if rows == "none" {
        // Each row of areas has a size.
        return String::new();
    }
    // Each row of areas with its size, which `repeat()` cannot be said beside.
    let areas: Vec<&str> = areas
        .split_inclusive('"')
        .collect::<Vec<_>>()
        .chunks(2)
        .fold((Vec::new(), 0), |(mut all, start), pair| {
            let end = start + pair.iter().map(|part| part.len()).sum::<usize>();
            all.push(areas[start..end].trim());
            (all, end)
        })
        .0;
    let tracks = parse_component_values(rows);
    if tracks
        .iter()
        .any(|v| matches!(v, ComponentValue::Function { name, .. } if name == "repeat"))
    {
        return String::new();
    }
    let mut out = String::new();
    let mut areas = areas.into_iter();
    let mut pending = areas.next();
    for v in tracks.iter().filter(|v| !v.is_whitespace()) {
        if !out.is_empty() {
            out.push(' ');
        }
        if !matches!(v, ComponentValue::Block { .. }) {
            let Some(area) = pending.take() else {
                return String::new();
            };
            out.push_str(area);
            pending = areas.next();
            if matches!(v, ComponentValue::Token(Token::Ident(name)) if name == "auto") {
                continue;
            }
            out.push(' ');
        }
        write_values(&mut out, std::slice::from_ref(v), false);
    }
    if pending.is_some() {
        return String::new();
    }
    if columns != "none" {
        write!(out, " / {columns}").unwrap();
    }
    out
}
