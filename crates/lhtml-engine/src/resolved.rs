//! Resolved values, by the rules of CSSOM: what a property of an element or of one of its
//! pseudo-elements is in the end, as text. For most properties that is the computed value; where the
//! standard asks for the used one it comes from the element's box, in CSS px without `zoom`.

use lhtml_css::computed::{Links, Named, custom, matrix, px, shorthand};
use lhtml_css::properties::{ComputedValues, Content, Display, Float, Position};
use lhtml_css::serialize::write_ident;
use lhtml_css::transform::TransformFunction;
use lhtml_css::values::{ComputedLength, ComputedLengthOrAuto};
use lhtml_css::{LonghandId as L, ShorthandId, StyleMap};
use lhtml_dom::NodeId;
use lhtml_layout::UsedTracks;
use lhtml_text::TextSystem;
use std::sync::Arc;

use crate::{DocumentSession, Engine, NodeBox, NodeBoxKind, on_engine_stack};

/// A pseudo-element whose values can be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PseudoElement {
    Before,
    After,
    FirstLine,
    FirstLetter,
    ScrollMarker,
    ScrollMarkerGroup,
    DetailsContent,
    PickerIcon,
    InterestButton,
    /// One the engine makes no styles for: it has what it inherits.
    Plain,
}

impl PseudoElement {
    /// The pseudo-element a string such as `::before` names. The four of CSS 2 also take one colon.
    pub fn from_name(name: &str) -> Option<PseudoElement> {
        let name = name.to_ascii_lowercase();
        let (name, old) = match name.strip_prefix("::") {
            Some(name) => (name, false),
            None => (name.strip_prefix(':')?, true),
        };
        Some(match name {
            "before" => PseudoElement::Before,
            "after" => PseudoElement::After,
            "first-line" => PseudoElement::FirstLine,
            "first-letter" => PseudoElement::FirstLetter,
            _ if old => return None,
            "scroll-marker" => PseudoElement::ScrollMarker,
            "scroll-marker-group" => PseudoElement::ScrollMarkerGroup,
            "details-content" => PseudoElement::DetailsContent,
            "picker-icon" => PseudoElement::PickerIcon,
            "interest-button" => PseudoElement::InterestButton,
            "marker"
            | "selection"
            | "placeholder"
            | "backdrop"
            | "file-selector-button"
            | "target-text"
            | "spelling-error"
            | "grammar-error" => PseudoElement::Plain,
            _ => return None,
        })
    }
}

/// `display` as it is on a flex or grid item, a float, an absolutely positioned box and the root.
fn blockified(display: Display) -> Display {
    match display {
        Display::Inline
        | Display::InlineBlock
        | Display::RubyText
        | Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableRow
        | Display::TableCell
        | Display::TableColumn
        | Display::TableColumnGroup
        | Display::TableCaption => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        Display::InlineGridLanes => Display::GridLanes,
        Display::InlineTable => Display::Table,
        Display::WebkitInlineBox => Display::WebkitBox,
        other => other,
    }
}

/// Whether children of a box with this `display` are flex or grid items.
fn holds_items(display: Display) -> bool {
    matches!(
        display,
        Display::Flex
            | Display::InlineFlex
            | Display::Grid
            | Display::InlineGrid
            | Display::GridLanes
            | Display::InlineGridLanes
            | Display::WebkitBox
            | Display::WebkitInlineBox
    )
}

fn is_grid(display: Display) -> bool {
    matches!(
        display,
        Display::Grid | Display::InlineGrid | Display::GridLanes | Display::InlineGridLanes
    )
}

fn margin(s: &ComputedValues, id: L) -> Option<ComputedLengthOrAuto> {
    Some(match id {
        L::MarginTop => s.margin_top,
        L::MarginRight => s.margin_right,
        L::MarginBottom => s.margin_bottom,
        L::MarginLeft => s.margin_left,
        _ => return None,
    })
}

fn padding(s: &ComputedValues, id: L) -> Option<ComputedLength> {
    Some(match id {
        L::PaddingTop => s.padding_top,
        L::PaddingRight => s.padding_right,
        L::PaddingBottom => s.padding_bottom,
        L::PaddingLeft => s.padding_left,
        _ => return None,
    })
}

/// The inset, and the one of the other side.
fn inset(s: &ComputedValues, id: L) -> Option<[ComputedLengthOrAuto; 2]> {
    Some(match id {
        L::Top => [s.top, s.bottom],
        L::Right => [s.right, s.left],
        L::Bottom => [s.bottom, s.top],
        L::Left => [s.left, s.right],
        _ => return None,
    })
}

fn is_px(value: ComputedLengthOrAuto) -> bool {
    matches!(value, ComputedLengthOrAuto::Length(ComputedLength::Px(_)))
}

/// Whether the value depends on the element's box. Without one it is the computed value.
fn needs_box(s: &ComputedValues, id: L) -> bool {
    if s.display == Display::None {
        return false;
    }
    let id = s.physical_longhand(id);
    match id {
        L::Width | L::Height | L::TransformOrigin => true,
        L::Transform => {
            let relative = |l: ComputedLength| !matches!(l, ComputedLength::Px(_));
            let relative = |f: &TransformFunction| matches!(f, TransformFunction::Translate(x, y, _) if relative(*x) || relative(*y));
            s.transform.iter().any(relative)
        }
        L::GridTemplateColumns | L::GridTemplateRows => is_grid(s.display),
        _ => {
            margin(s, id).is_some_and(|value| !is_px(value))
                || padding(s, id).is_some_and(|value| !matches!(value, ComputedLength::Px(_)))
                || inset(s, id).is_some_and(|[own, _]| s.position != Position::Static && !is_px(own))
        }
    }
}

/// The used tracks as css-grid-2 §7.2.6 lists them: sizes with the names of the lines between.
fn track_list(tracks: &UsedTracks, zoom: f32) -> String {
    let mut out = String::new();
    let mut names = tracks.names.clone();
    names.sort_by_key(|(line, _)| *line);
    let mut names = names.into_iter().peekable();
    let lines = tracks.subgrid.unwrap_or(tracks.sizes.len());
    if tracks.subgrid.is_some() {
        out.push_str("subgrid");
    } else if tracks.sizes.is_empty() {
        return "none".into();
    }
    for line in 0..=lines {
        let mut list = String::new();
        while let Some((_, name)) = names.next_if(|(at, _)| *at == line) {
            list.push_str(if list.is_empty() { "" } else { " " });
            write_ident(&mut list, &name);
        }
        let mut part = |text: &str| {
            out.push_str(if out.is_empty() { "" } else { " " });
            out.push_str(text);
        };
        if !list.is_empty() || tracks.subgrid.is_some() {
            part(&format!("[{list}]"));
        }
        if let Some(size) = tracks.sizes.get(line) {
            let mut text = String::new();
            px(size / zoom, &mut text);
            part(&text);
        }
    }
    out
}

fn in_px(value: f32) -> String {
    let mut out = String::new();
    px(value, &mut out);
    out
}

// The cascade also stores inherited tokens such as word-space-transform in the custom map.
// A CSS custom property needs a name after the two dashes.
fn is_custom_property(name: &str) -> bool {
    name.starts_with("--") && name.len() > 2
}

impl DocumentSession {
    /// The nearest element around that makes a box: one with `display: contents` makes none.
    fn box_parent(&self, node: NodeId) -> Option<NodeId> {
        let mut up = self.document.inheritance_parent(node);
        while let Some(id) = up {
            if self.styles.get(id)?.display != Display::Contents {
                return Some(id);
            }
            up = self.document.inheritance_parent(id);
        }
        None
    }

    /// Whether neither the element nor one around it is taken out by `display`.
    fn has_box(&self, node: NodeId, s: &ComputedValues) -> bool {
        let shown = |id| self.styles.get(id).is_none_or(|s| s.display != Display::None);
        !matches!(s.display, Display::None | Display::Contents)
            && std::iter::successors(Some(node), |&id| self.document.inheritance_parent(id)).all(shown)
    }

    fn is_item(&self, around: Option<NodeId>) -> bool {
        around
            .and_then(|id| self.styles.get(id))
            .is_some_and(|parent| holds_items(parent.display))
    }

    /// The used value, for the properties that have one when the element has a box.
    fn used_value(&self, node: NodeId, s: &ComputedValues, id: L) -> Option<String> {
        let id = s.physical_longhand(id);
        if !needs_box(s, id) {
            return None;
        }
        let boxes: Vec<NodeBox> = self.node_boxes(node);
        let boxes: Vec<_> = boxes.into_iter().filter(|b| b.kind != NodeBoxKind::Split).collect();
        let first = boxes.first()?;
        let placed = self.placed(node)?;
        let zoom = self.effective_zoom(node);
        let around = placed.around;
        let inline = first.kind == NodeBoxKind::Inline;
        // A length of the style is without zoom, so its basis has to be too.
        let of = |value: ComputedLength, basis: f32| value.resolve(Some(basis / zoom));
        match id {
            // The two do not apply to an inline box.
            L::Width | L::Height if inline => None,
            L::Width | L::Height => {
                let border = s.box_sizing == lhtml_css::properties::BoxSizing::BorderBox;
                let size = |b: &NodeBox| if border { b.border } else { b.content };
                Some(in_px(if id == L::Width {
                    size(first).width / zoom
                } else {
                    // Its pieces in columns are one height together.
                    boxes.iter().map(|b| size(b).height).sum::<f32>() / zoom
                }))
            }
            L::Transform | L::TransformOrigin => {
                let size = if s.transform_box.is_content_box() {
                    first.content
                } else {
                    first.border
                };
                let (width, height) = if inline {
                    (0., 0.)
                } else {
                    (size.width / zoom, size.height / zoom)
                };
                let mut out = String::new();
                if id == L::Transform {
                    matrix(s.transform_only(width, height), &mut out);
                } else {
                    let origin = &s.transform_origin;
                    px(origin.x.resolve(Some(width)), &mut out);
                    out.push(' ');
                    px(origin.y.resolve(Some(height)), &mut out);
                    if origin.z != 0. {
                        out.push(' ');
                        px(origin.z, &mut out);
                    }
                }
                Some(out)
            }
            L::GridTemplateColumns | L::GridTemplateRows => {
                let axes = self.fragments.grids.get(&node)?;
                let tracks = axes[usize::from(id == L::GridTemplateRows)].as_ref()?;
                Some(track_list(tracks, zoom))
            }
            _ => {
                if let Some(value) = padding(s, id) {
                    return Some(in_px(of(value, around.width)));
                }
                if let Some(value) = margin(s, id) {
                    let used = &placed.margin;
                    return Some(in_px(match value {
                        ComputedLengthOrAuto::Length(value) => of(value, around.width),
                        _ if inline => 0.,
                        _ if id == L::MarginTop => used.top / zoom,
                        _ if id == L::MarginRight => used.right / zoom,
                        _ if id == L::MarginBottom => used.bottom / zoom,
                        _ => used.left / zoom,
                    }));
                }
                let [own, other] = inset(s, id)?;
                let basis = if matches!(id, L::Top | L::Bottom) {
                    around.height
                } else {
                    around.width
                };
                let side = |value| match value {
                    ComputedLengthOrAuto::Length(value) => Some(of(value, basis)),
                    _ => None,
                };
                match (side(own), s.position) {
                    (Some(value), _) => Some(in_px(value)),
                    // It moves by the other side, or not at all.
                    (None, Position::Relative) => Some(in_px(-side(other).unwrap_or(0.))),
                    (None, Position::Absolute | Position::Fixed) => {
                        let (b, m) = (first.border, &placed.margin);
                        let far = match id {
                            L::Top => b.y - m.top - around.y,
                            L::Left => b.x - m.left - around.x,
                            L::Right => around.right() - b.right() - m.right,
                            _ => around.bottom() - b.bottom() - m.bottom,
                        };
                        Some(in_px(far / zoom))
                    }
                    (None, _) => None,
                }
            }
        }
    }

    /// A longhand's resolved value, from the element's own values or its pseudo-element's.
    fn longhand_text(&self, node: NodeId, pseudo: Option<PseudoElement>, s: &ComputedValues, id: L) -> String {
        let id = s.physical_longhand(id);
        // The box around: the element itself is around its pseudo-elements.
        let around = match pseudo {
            None => self.box_parent(node),
            Some(_) if s.display == Display::Contents => self.box_parent(node),
            Some(_) => Some(node),
        };
        let absolute = s.position.is_absolute();
        match id {
            L::Display => {
                let root = pseudo.is_none() && self.document.document_element() == Some(node);
                let block = root || absolute || s.float != Float::None || self.is_item(around);
                if matches!(s.display, Display::None | Display::Contents) && !(root && s.display == Display::Contents) {
                    return s.text(id, &Links::NONE);
                }
                let mut shown = ComputedValues::initial();
                shown.display = match s.display {
                    Display::Contents => Display::Block,
                    display if block => blockified(display),
                    display => display,
                };
                return shown.text(id, &Links::NONE);
            }
            // An absolutely positioned box does not float (CSS 2 §9.7).
            L::Float if absolute => return "none".into(),
            // The automatic minimum is only for flex and grid items (css-sizing-3 §5.1).
            L::MinWidth | L::MinHeight => {
                let value = if id == L::MinWidth { s.min_width } else { s.min_height };
                let auto = matches!(value, ComputedLengthOrAuto::Auto | ComputedLengthOrAuto::AutoMin(_));
                if auto && !(self.is_item(around) && !absolute && self.has_box(node, s)) {
                    return in_px(0.);
                }
            }
            // Lanes have tracks in one axis only, so there is nothing to take over from the other.
            L::GridTemplateColumns | L::GridTemplateRows if is_grid(s.display) => {
                let columns = id == L::GridTemplateColumns;
                let own = if columns { &s.grid_columns } else { &s.grid_rows };
                let around = around.and_then(|id| self.styles.get(id));
                let lanes = around.is_some_and(|p| {
                    matches!(p.display, Display::GridLanes | Display::InlineGridLanes) && p.lanes_are_rows() == columns
                });
                if own.subgrid && lanes {
                    return "none".into();
                }
            }
            L::Content if s.content.is_none() => {
                if matches!(pseudo, Some(PseudoElement::Before | PseudoElement::After)) {
                    return "none".into();
                }
            }
            _ => {}
        }
        if pseudo.is_none()
            && let Some(value) = self.used_value(node, s, id)
        {
            return value;
        }
        let image = |index: usize| self.background_urls.get(index).cloned();
        if id == L::Content
            && let Some(Content::Items(items)) = &s.content
            && self.styles.content_images(items).next().is_some()
        {
            return self.content_with_images(s, items);
        }
        s.text(id, &Links { image: &image })
    }

    /// `content` with images between its other parts, which the style map keeps.
    fn content_with_images(&self, s: &ComputedValues, items: &Arc<[lhtml_css::properties::ContentItem]>) -> String {
        let mut parts = Vec::new();
        let mut images = self.styles.content_images(items).peekable();
        let image = |index: usize| self.background_urls.get(index).cloned();
        let mut one = s.clone();
        for at in 0..=items.len() {
            while let Some((_, slots, density)) = images.next_if(|(before, ..)| *before == at) {
                one.content = Some(Content::Image((slots, density)));
                parts.push(one.text(L::Content, &Links { image: &image }));
            }
            if let Some(item) = items.get(at) {
                one.content = Some(Content::Items(Arc::from([item.clone()])));
                parts.push(one.text(L::Content, &Links::NONE));
            }
        }
        parts.join(" ")
    }

    fn named_text(&self, node: NodeId, pseudo: Option<PseudoElement>, s: &ComputedValues, name: &Named) -> String {
        match name {
            Named::Longhand(id) => self.longhand_text(node, pseudo, s, *id),
            // The tracks of a grid shorthand are the computed ones: the used ones include tracks
            // that no template has.
            Named::Shorthand(id @ (ShorthandId::Grid | ShorthandId::GridTemplate)) => {
                shorthand(*id, &|id| s.text(id, &Links::NONE))
            }
            Named::Shorthand(id) => shorthand(*id, &|id| self.longhand_text(node, pseudo, s, id)),
            Named::Custom(name) if !is_custom_property(name) => String::new(),
            Named::Custom(name) => s.custom.get(name).map(|value| custom(value)).unwrap_or_default(),
        }
    }

    /// The custom properties an element or a pseudo-element has, in the order of their names.
    fn custom_names(s: &ComputedValues) -> Vec<String> {
        s.custom
            .keys()
            .filter(|name| is_custom_property(name))
            .cloned()
            .collect()
    }
}

impl<T: TextSystem + Send> Engine<T> {
    /// The computed values of an element or its pseudo-element; `None` for an element that is not in
    /// the document or in none of its styled parts.
    fn values_of(
        &mut self,
        session: &mut DocumentSession,
        node: NodeId,
        pseudo: Option<PseudoElement>,
    ) -> Option<Arc<ComputedValues>> {
        let own = session.styles.get(node)?.clone();
        let Some(pseudo) = pseudo else { return Some(own) };
        let pick = |styles: &StyleMap| match pseudo {
            PseudoElement::Before => styles.before(node).cloned(),
            PseudoElement::After => styles.after(node).cloned(),
            PseudoElement::FirstLine => styles.first_line(node).cloned(),
            PseudoElement::ScrollMarker => styles.scroll_marker(node).cloned(),
            PseudoElement::ScrollMarkerGroup => styles.scroll_marker_group(node).cloned(),
            PseudoElement::DetailsContent => styles.details_content(node).map(|slot| slot.style.clone()),
            PseudoElement::PickerIcon => styles.picker_icon(node).cloned(),
            PseudoElement::InterestButton => styles.interest_button(node).cloned(),
            PseudoElement::FirstLetter | PseudoElement::Plain => None,
        };
        let mut found = pick(&session.styles);
        if found.is_none()
            && matches!(
                pseudo,
                PseudoElement::Before
                    | PseudoElement::After
                    | PseudoElement::ScrollMarker
                    | PseudoElement::InterestButton
            )
        {
            found = on_engine_stack(|| pick(self.absent_styles(session)));
        }
        if pseudo == PseudoElement::FirstLetter && session.styles.has_first_letter(node) {
            let metrics = |style: &ComputedValues| self.font_units(style);
            found = session.styles.letter_resolver(&session.document, metrics)(node, &own);
        }
        Some(found.unwrap_or_else(|| Arc::new(ComputedValues::inheriting(&own))))
    }

    /// The resolved value of a property, a shorthand or a custom property for an element or one of its
    /// pseudo-elements, as CSSOM serialises it. It is empty when the property has no such value: an
    /// unknown name, an element outside the document, a shorthand whose parts it cannot say.
    ///
    /// After [`Engine::update_styles`] this lays the page out only when the value depends on a box.
    pub fn resolved_value(
        &mut self,
        session: &mut DocumentSession,
        node: NodeId,
        pseudo: Option<PseudoElement>,
        name: &str,
    ) -> String {
        let Some(name) = Named::new(name) else {
            return String::new();
        };
        let Some(mut style) = self.values_of(session, node, pseudo) else {
            return String::new();
        };
        let boxed = session.unlaid.is_some()
            && pseudo.is_none()
            && match &name {
                Named::Longhand(id) => needs_box(&style, *id),
                Named::Shorthand(ShorthandId::Grid | ShorthandId::GridTemplate) => false,
                Named::Shorthand(id) => id.longhands().iter().any(|id| needs_box(&style, *id)),
                Named::Custom(_) => false,
            };
        if boxed {
            self.finish_layout(session);
            // Layout can change which marker is current, and styles with it.
            style = session.styles.get(node).cloned().unwrap_or(style);
        }
        session.named_text(node, pseudo, &style, &name)
    }

    /// The custom properties that an element or one of its pseudo-elements has, or `None` for an
    /// element without values, which is not in the document.
    pub fn custom_properties(
        &mut self,
        session: &mut DocumentSession,
        node: NodeId,
        pseudo: Option<PseudoElement>,
    ) -> Option<Vec<String>> {
        let style = self.values_of(session, node, pseudo)?;
        Some(DocumentSession::custom_names(&style))
    }
}
