//! Declarative controls: elements that do without scripts what pages of an application need. The
//! host parses data, performs I/O and owns the address bar. Display strings always become text
//! nodes.
pub(crate) mod forms;
pub(crate) mod input;
mod list;
pub(crate) use forms::link_name;
use lhtml_display_list::{AccessibleRegion, Rect};
use lhtml_dom::{Document, NodeId, QualName};
use lhtml_layout::{Affine, BoxFragment, Fragment, Scrolled};
use std::collections::{BTreeMap, HashMap};

/// The host maps its settings to CSS variables. All values have a CSS type.
#[derive(Clone, Debug, PartialEq)]
pub enum ThemeValue {
    Color([u8; 4]),
    Pixels(f32),
    Number(f32),
    Text(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Theme {
    /// One of five, matched exactly (`dark`, `paper`, `light`, `graphite`, `midnight`); any other
    /// is dark.
    pub name: String,
    pub properties: BTreeMap<String, ThemeValue>,
}

/// One API's card. `key` names it for the host's fold memory: the host saves what
/// [`HostEvent::Fold`] reports and hands it back as `open`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApiCard {
    /// The card's name for the fold memory; the title when empty.
    pub key: String,
    pub title: String,
    /// Shown as a link only when it is an `https:` URL, see `safe_url`.
    pub documentation: Option<String>,
    pub parts: Vec<String>,
    pub used_calls: Vec<String>,
    pub unused_calls: Vec<String>,
    /// Open or folded as the host remembers it; `None` leaves it as the engine has it (at
    /// first folded, unless it is the only card).
    pub open: Option<bool>,
}

/// What a list of API cards draws: a title line, the cards, and a line for when there are none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApiCards {
    pub title: Option<String>,
    pub empty: Option<String>,
    pub cards: Vec<ApiCard>,
}

/// A named icon, a logo's letters, and a data state with its progress. The marks are plain
/// characters, and each has an accessible name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icon {
    pub name: Option<String>,
    pub letters: String,
    pub state: Option<String>,
    /// 0 to 1, shown while backfilling.
    pub progress: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ElementData {
    Theme(Theme),
    SelectTab(String),
    ApiCards(ApiCards),
    Side {
        tool: String,
        pick: String,
    },
    Icon(Icon),
    /// A `details` element's open state as the host remembers it; the `open` attribute is left as
    /// parsed.
    Open(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    /// The address to show: `#name` for a named lm-tabs' first tab, `#name/key` for the
    /// others (see [`parse_address`]); [`crate::Engine::navigate`] reads it back.
    Fragment(String),
    MenuAction(String),
    /// An `https:` URL the host may open.
    OpenDocumentation(String),
    /// A card or a `details` was opened or folded: the host keeps it for the next
    /// [`ApiCard::open`] or [`ElementData::Open`]. For a details, `node` is the details and
    /// `key` its `id`, else its `data-key`, else empty.
    Fold {
        node: NodeId,
        key: String,
        open: bool,
    },
    /// A scroll. `target` a scroll container the engine moved, by `dx`/`dy` (the session
    /// holds its offset, [`crate::DocumentSession::scroll_offset`]); or, for what was left
    /// for the document, the part or box under the pointer, the host scrolling by the delta.
    Scroll {
        target: Option<NodeId>,
        dx: f32,
        dy: f32,
    },
    /// A form was submitted (HTML §4.10.21): the host makes the request, the engine never
    /// touches the network. `action` is resolved against the document's base URL;
    /// `method` is `get` (the host puts `body` in the action's query) or `post`; `body` is
    /// `application/x-www-form-urlencoded`.
    Submit {
        action: String,
        method: String,
        body: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Tab,
    BackTab,
    Enter,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Escape,
    ContextMenu,
    /// Deletes the character before the caret in a text field.
    Backspace,
    /// Deletes the character after the caret in a text field.
    Delete,
}
/// Coordinates are document CSS pixels. A host sends Hold when the touch timer fires.
/// Input with a coordinate or a delta that is not finite is dropped.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// Text typed into the focused text field, after the host's IME (Space comes as
    /// [`Key::Space`]); control characters are dropped.
    Text(String),
    /// A click (a press and release in one place): it activates and focuses.
    Pointer {
        x: f32,
        y: f32,
        secondary: bool,
    },
    /// The pointer moved over the document: `:hover` follows it.
    PointerMove {
        x: f32,
        y: f32,
    },
    /// The pointer left the document: nothing is hovered.
    PointerLeave,
    /// The primary button went down: the element under it is `:active` until
    /// [`Input::PointerUp`] and takes focus. The click itself is still [`Input::Pointer`].
    PointerDown {
        x: f32,
        y: f32,
    },
    PointerUp {
        x: f32,
        y: f32,
    },
    Key(Key),
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    TouchStart {
        x: f32,
        y: f32,
        ms: u64,
    },
    TouchMove {
        x: f32,
        y: f32,
    },
    TouchEnd {
        x: f32,
        y: f32,
        ms: u64,
    },
    Hold {
        ms: u64,
    },
    TouchCancel,
    /// The window or the document lost focus: an open menu closes.
    Blur,
}

#[derive(Clone, Debug)]
struct Part {
    owner: NodeId,
    role: &'static str,
    name: String,
    action: Action,
    selected: Option<bool>,
    expanded: Option<bool>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Read,
    Group,
    Tab(usize),
    Card(usize),
    Link(usize),
    /// A details' summary: opens or closes its details (HTML 4.11.1).
    Summary,
    Menu,
    Item(usize),
    /// One of the page's own form controls (HTML §4.10).
    Form,
}

#[derive(Clone, Debug)]
struct Tab {
    key: String,
    button: NodeId,
    panel: NodeId,
}
#[derive(Clone, Debug)]
struct Card {
    button: NodeId,
    label: NodeId,
    detail: NodeId,
    description: NodeId,
    link: NodeId,
    open: bool,
    data: ApiCard,
}

#[derive(Clone, Debug)]
enum Control {
    Theme {
        label: NodeId,
    },
    Tabs {
        /// `None` for an lm-tabs without a name: it has no address.
        name: Option<String>,
        tabs: Vec<Tab>,
        selected: usize,
    },
    Cards {
        title: NodeId,
        empty: NodeId,
        empty_text: String,
        cards: Vec<Card>,
    },
    Icon {
        label: NodeId,
        base: String,
    },
    Side {
        tool: NodeId,
        pick: NodeId,
    },
    Menu {
        popup: NodeId,
        items: Vec<(NodeId, String)>,
        /// The `id` of the element (or an ancestor) it is the context menu of.
        target: Option<String>,
        /// A menu without `for` opens for the whole page only with `global`.
        global: bool,
    },
}
#[derive(Clone, Debug)]
struct OpenMenu {
    owner: NodeId,
    popup: NodeId,
    return_to: Option<NodeId>,
    x: f32,
    y: f32,
    /// Opened by a long press: the on-screen keyboard's room may change the height.
    by_hold: bool,
}
#[derive(Clone, Debug)]
struct Touch {
    x: f32,
    y: f32,
    ms: u64,
    /// The hold opened a menu; the finger is still down.
    fired: bool,
}

/// A painted text run of the focused text field: where, its text, its glyphs' clusters and x.
type Run = (lhtml_layout::Rect, String, Vec<(u32, f32)>);

/// A painted box or text: whose it is, where, and the scrollports and clips around it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Elements {
    controls: BTreeMap<NodeId, Control>,
    permissions: BTreeMap<NodeId, PermissionControl>,
    pub(super) permission_images: HashMap<String, crate::Resource>,
    parts: HashMap<NodeId, Part>,
    /// What was painted where, for the page as last painted.
    pub(super) hits: lhtml_paint::Hits,
    /// Each inline SVG's painted elements, in its content box.
    pub(super) svg_regions: HashMap<NodeId, Vec<crate::loading::SvgRegion>>,
    /// The parts with a region, in the order of the document.
    stops: Vec<NodeId>,
    /// The scroll bars of the list boxes, as last painted.
    bars: Vec<list::Bar>,
    bar_press: Option<list::Press>,
    pub(super) focus: Option<NodeId>,
    open: Option<OpenMenu>,
    touch: Option<Touch>,
    pub(super) theme_css: String,
    /// The host's scroll offset of the document, in CSS px ([`crate::Engine::set_scroll`]).
    pub(super) scroll: (f32, f32),
    /// The regions' names' bytes in the list being painted.
    name_bytes: usize,
    /// The page's own form controls (HTML §4.10).
    pub(super) forms: forms::Forms,
    /// The focused text field's runs while painting: where each is, its text and its
    /// glyphs' clusters and x.
    runs: Vec<Run>,
}

impl Elements {
    /// Whether a finger is down (a touch press not yet ended or cancelled).
    pub(super) fn finger_down(&self) -> bool {
        self.touch.is_some()
    }

    /// Drops a touch press that has not finished: a scroll cancels it.
    pub(super) fn cancel_press(&mut self) {
        self.touch = None;
    }
}

/// A region's name within the display list's limits: at most
/// [`lhtml_display_list::MAX_NAME_BYTES`], cut at a character's boundary.
fn region_name(name: &str) -> &str {
    let mut end = name.len().min(lhtml_display_list::MAX_NAME_BYTES);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

fn attr(doc: &Document, n: NodeId, key: &str) -> String {
    doc.attr(n, key).unwrap_or("").to_owned()
}
fn child(doc: &mut Document, parent: NodeId, tag: &str) -> NodeId {
    let node = doc.create_element(QualName::html(tag), vec![]);
    doc.append_child(parent, node);
    node
}
fn text(doc: &mut Document, parent: NodeId, value: &str) -> NodeId {
    let n = doc.create_text(value);
    doc.append_child(parent, n);
    n
}
fn visible(doc: &mut Document, n: NodeId, show: bool) {
    doc.set_attribute(n, "data-lm-hidden", if show { "no" } else { "yes" });
}
fn mark_selected(doc: &mut Document, n: NodeId, selected: bool) {
    doc.set_attribute(n, "data-lm-selected", if selected { "yes" } else { "no" });
}

/// The data states, with a mark each.
const STATES: &[(&str, &str, &str)] = &[
    ("fetching", "↻", "Fetching now"),
    ("next", "→", "Next in line"),
    ("backfilling", "⇤", "Backfilling history"),
    ("queued", "…", "Queued for download"),
    ("new", "✦", "New data should be available"),
    ("held", "‖", "Held: updates paused"),
    ("current", "✓", "Up to date"),
    ("blocked", "⊘", "Not collected by this feed"),
    ("closed", "■", "Closed: archive complete"),
    ("retired", "†", "Retired: no longer listed, history only"),
];

/// The named icons, with a mark each; any other name is drawn as `plug`.
const NAMED: &[(&str, &str)] = &[
    ("lambda", "λ"),
    ("key", "⚿"),
    ("logout", "⇥"),
    ("eye", "◉"),
    ("trash", "⌫"),
    ("plug", "⏚"),
];

/// The state's words, with the percent while backfilling.
pub fn data_label(state: &str, progress: Option<f32>) -> String {
    let words = STATES.iter().find(|s| s.0 == state).map_or(state, |s| s.2).to_owned();
    match progress {
        Some(p) if state == "backfilling" && p.is_finite() => {
            format!("{words} ({}%)", (p.clamp(0., 1.) * 100.).round())
        }
        _ => words,
    }
}

/// What an lm-icon shows and its accessible name.
fn icon_text(icon: &Icon, base: &str) -> (String, String) {
    let mut shown = match &icon.name {
        Some(name) => NAMED.iter().find(|n| n.0 == name).map_or("⏚", |n| n.1).to_owned(),
        None => icon.letters.clone(),
    };
    let mut label = if base.is_empty() {
        icon.name.clone().unwrap_or_else(|| icon.letters.clone())
    } else {
        base.to_owned()
    };
    if let Some(state) = icon.state.as_deref().filter(|s| !s.is_empty()) {
        let mark = STATES.iter().find(|s| s.0 == state).map_or(state, |s| s.1);
        shown = format!("{shown} {mark}").trim().to_owned();
        let words = data_label(state, icon.progress);
        label = if label.is_empty() {
            words
        } else {
            format!("{label}: {words}")
        };
    }
    (shown, label)
}

/// An `https:` URL with nothing that could break out of an attribute.
fn safe_url(url: &str) -> Option<String> {
    let url = url.trim();
    let scheme = url.get(..8)?;
    (scheme.eq_ignore_ascii_case("https://")
        && url.len() > 8
        && !url
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>')))
    .then(|| url.to_owned())
}

/// Rendering only. These labels and marks have no action, focus or permission state.
#[derive(Clone, Debug)]
struct PermissionControl {
    label: &'static str,
    path: &'static str,
    icon: Option<(lhtml_layout::ImageInfo, f32)>,
}

impl PermissionControl {
    fn new(doc: &Document, node: NodeId, tag: &str) -> Option<Self> {
        // Original marks on a 24-unit square. The microphone's inner contour
        // winds with the outer one, so evenodd leaves the grille open.
        const MIC: &str = "M8 6C8 1 16 1 16 6V11C16 16 8 16 8 11Z M10 6H14V10H10Z M4 10H6C6 19 18 19 18 10H20C20 15 17 18 13 19V22H11V19C7 18 4 15 4 10Z";
        const CAMERA: &str = "M2 5H15V19H2Z M17 10L22 6V18L17 14Z";
        const INSTALL: &str = "M10 2H14V10H19L12 17L5 10H10Z M3 16H6V19H18V16H21V22H3Z";
        const LOCATION: &str =
            "M12 22C9 18 4 13 4 9C4 0 20 0 20 9C20 13 15 18 12 22Z M12 6C8 6 8 12 12 12C16 12 16 6 12 6Z";
        const PRECISE: &str = "M11 1H13V4H20V11H23V13H20V20H13V23H11V20H4V13H1V11H4V4H11Z M6 6V18H18V6Z M9 9H15V15H9Z";
        let attr = |name: &str, value| doc.attr(node, name).is_some_and(|v| v.eq_ignore_ascii_case(value));
        let (label, path) = match tag {
            "geolocation" if attr("accuracymode", "precise") => ("Share precise location", PRECISE),
            "geolocation" => ("Share location", LOCATION),
            "install" => ("Install", INSTALL),
            "microphone" => ("Use microphone", MIC),
            "usermedia" if attr("type", "microphone") => ("Use microphone", MIC),
            "usermedia" | "camera" => ("Use camera", CAMERA),
            _ => return None,
        };
        Some(Self {
            label: if attr("displayhint", "icon-only") { "" } else { label },
            path,
            icon: None,
        })
    }

    fn image(
        &self,
        style: &lhtml_css::ComputedValues,
        images: &mut HashMap<String, crate::Resource>,
    ) -> Option<(lhtml_layout::ImageInfo, f32)> {
        use lhtml_css::Rgba;
        use lhtml_css::values::{ComputedLengthOrNone, ValueParser};
        let em = style.font_size;
        let max = match style.max_height {
            ComputedLengthOrNone::Length(h) => h.resolve(Some(em)),
            _ => 1.5 * em,
        };
        let size = style
            .height
            .resolve(Some(em))
            .unwrap_or(em)
            .min(max)
            .max(style.min_height.resolve(Some(em)).unwrap_or(0.))
            .clamp(0., 1.5 * em);
        if style.display == lhtml_css::properties::Display::None || size == 0. {
            return None;
        }
        let gap = if self.label.is_empty() {
            0.
        } else {
            style
                .margin_inline_end
                .resolve(Some(em))
                .unwrap_or(0.)
                .clamp(0., 3. * em)
        };
        // Only numbers, validated colours and fixed paths enter the local resource.
        let paint = |name: &str, default: Rgba| {
            let color = style
                .custom
                .get(name)
                .and_then(|value| {
                    let mut p = ValueParser::new(value);
                    let c = if p.keyword("none") {
                        Rgba::TRANSPARENT
                    } else {
                        p.color()?.resolve(style.color)
                    };
                    p.is_exhausted().then_some(c)
                })
                .unwrap_or(default);
            format!(
                "{name}='#{:02x}{:02x}{:02x}' {name}-opacity='{}'",
                color.r,
                color.g,
                color.b,
                f32::from(color.a) / 255.
            )
        };
        let fill = paint("fill", style.color);
        let stroke = paint("stroke", Rgba::TRANSPARENT);
        let width = style.stroke_width.resolve(Some(size)) * 24. / size;
        let rule = if style
            .custom
            .get("fill-rule")
            .is_some_and(|v| ValueParser::new(v).keyword("nonzero"))
        {
            "nonzero"
        } else {
            "evenodd"
        };
        let bytes = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'>\
            <path d='{}' {fill} fill-rule='{rule}' {stroke} stroke-width='{width}'/></svg>",
            self.path
        )
        .into_bytes();
        let hash = lhtml_display_list::Fingerprint::of(&bytes);
        let url = format!("urn:sha256:{}", hash.to_hex());
        if images.len() >= crate::MAX_IMAGES && !images.contains_key(&url) {
            return None;
        }
        let resource = images.entry(url.clone()).or_insert_with(|| crate::Resource {
            url: url::Url::parse(&url).unwrap(),
            media_type: Some(crate::ImageFormat::Svg.media_type().into()),
            bytes,
        });
        Some((
            lhtml_layout::ImageInfo {
                url,
                media_type: resource.media_type.clone(),
                svg: Some(lhtml_image::svg::NaturalSize {
                    width: Some(size),
                    height: Some(size),
                    ratio: Some(1.),
                }),
                embedded_svg: false,
                inline_svg: false,
                orientation: 1,
                width: size,
                height: size,
                fingerprint: Some(hash.0),
            },
            gap,
        ))
    }
}

/// The lm-* sheet. Colours fall back to the page's own theme variables (`--panel`, `--accent`,
/// `--text`) before the light defaults, so a dark page keeps its contrast without defining
/// `--lm-*`. lm-theme draws nothing.
pub(super) const UA: &str = r#"
geolocation, usermedia, install, camera, microphone { display:inline-block; white-space:nowrap; }
::permission-icon { margin-inline-end:0.35em; }
lm-tabs,lm-api-cards,lm-side,lm-menu,lm-tab,lm-popup,lm-card-details,lm-card-button,lm-item,lm-doc-link,lm-cards-title,lm-cards-empty {display:block}
lm-theme {display:none}
lm-icon,lm-tab-button,lm-menu-button {display:inline-block}
lm-tab-button,lm-card-button,lm-menu-button,lm-item {padding:3px 6px}
lm-tab-button[data-lm-selected=yes] {background-color:var(--lm-accent,var(--accent,#375a88));color:var(--lm-on-accent,white)}
lm-card-button,lm-menu-button {background-color:var(--lm-surface,var(--panel,#e4e9ef));color:var(--lm-text,var(--text,currentcolor))}
lm-card-button {white-space:nowrap}
lm-card-details {padding:4px 8px}
lm-doc-link {color:var(--lm-accent,var(--accent,#375a88))}
lm-popup {width:160px;background-color:var(--lm-surface,var(--panel,#e4e9ef));color:var(--lm-text,var(--text,currentcolor))}
lm-menu-slot {display:block;height:0}
[data-lm-hidden=yes] {display:none !important}
"#;

/// The address of a named lm-tabs' tab, as it stands in a link: `#name` for the first tab,
/// `#name/key` for the others. Only what would break the address is encoded (`%`, `#`, white space
/// and controls, quotes, angle brackets, backquote); [`parse_address`] decodes the whole address
/// before it splits it.
pub fn tab_address(name: &str, key: Option<&str>) -> String {
    fn encode(out: &mut String, text: &str) {
        for c in text.chars() {
            if c.is_control() || c.is_whitespace() || matches!(c, '%' | '#' | '"' | '<' | '>' | '`') {
                let mut buffer = [0; 4];
                for b in c.encode_utf8(&mut buffer).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            } else {
                out.push(c)
            }
        }
    }
    let mut address = String::from("#");
    encode(&mut address, name);
    if let Some(key) = key {
        address.push('/');
        encode(&mut address, key);
    }
    address
}

/// An address read back: decoded, then split at the first `/` into the name and the tab's key
/// (empty for the first tab).
pub fn parse_address(address: &str) -> (String, String) {
    let raw = address.strip_prefix('#').unwrap_or(address);
    let b = raw.as_bytes();
    let mut bytes = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(hex) = b.get(i + 1..i + 3)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            bytes.push(v);
            i += 3;
            continue;
        }
        bytes.push(b[i]);
        i += 1;
    }
    let decoded = String::from_utf8_lossy(&bytes);
    match decoded.split_once('/') {
        Some((name, key)) => (name.to_owned(), key.to_owned()),
        None => (decoded.into_owned(), String::new()),
    }
}

impl Elements {
    pub(super) fn is_empty(&self) -> bool {
        self.controls.is_empty() && self.forms.is_empty() && self.permissions.is_empty()
    }

    pub(super) fn permission_content(&self, node: NodeId) -> Option<lhtml_layout::ControlContent> {
        let control = self.permissions.get(&node)?;
        Some(lhtml_layout::ControlContent {
            text: control.label.into(),
            icon: control.icon.clone(),
            ..Default::default()
        })
    }

    pub(super) fn style_permissions(&mut self, styles: &lhtml_css::StyleMap) {
        self.permission_images.clear();
        for (&node, control) in &mut self.permissions {
            control.icon = styles
                .permission_icon(node)
                .and_then(|style| control.image(style, &mut self.permission_images));
        }
    }
    /// Whether the kit's own widgets (menus, tabs, ...) are on the page; form controls
    /// and summaries alone leave focus and hit testing to the document.
    pub(super) fn has_widgets(&self) -> bool {
        !self.controls.is_empty()
    }
    fn part(&mut self, node: NodeId, owner: NodeId, role: &'static str, name: String, action: Action) {
        self.parts.insert(
            node,
            Part {
                owner,
                role,
                name,
                action,
                selected: None,
                expanded: None,
            },
        );
    }

    /// The lm-menu whose popup is open.
    pub(super) fn open_menu(&self) -> Option<NodeId> {
        self.open.as_ref().map(|m| m.owner)
    }

    pub(super) fn discover(doc: &mut Document) -> Self {
        Self::discover_after(doc, Self::default(), |_| true)
    }

    /// As [`Elements::discover`], when `known` was found in an earlier state of the document: the widgets that are
    /// still `here` keep what they made and show, and form controls what the reader gave them.
    pub(super) fn discover_after(doc: &mut Document, known: Self, here: impl Fn(NodeId) -> bool) -> Self {
        let mut ui = Self {
            focus: known.focus.filter(|&n| here(n)),
            open: known.open.filter(|menu| here(menu.owner)),
            touch: known.touch,
            scroll: known.scroll,
            ..Self::default()
        };
        ui.controls = known.controls.into_iter().filter(|&(n, _)| here(n)).collect();
        if ui
            .controls
            .values()
            .any(|control| matches!(control, Control::Theme { .. }))
        {
            ui.theme_css = known.theme_css;
        }
        // the page's own parts are found again below
        ui.parts = known
            .parts
            .into_iter()
            .filter(|(n, part)| here(*n) && !matches!(part.action, Action::Form | Action::Summary))
            .collect();
        let nodes: Vec<_> = doc.shadow_including_descendants(NodeId::DOCUMENT).collect();
        for n in nodes {
            let Some(element) = doc.element(n) else { continue };
            if element.name.ns != lhtml_dom::Namespace::Html {
                continue;
            }
            if let Some(control) = PermissionControl::new(doc, n, &element.name.local) {
                ui.permissions.insert(n, control);
                continue;
            }
            if !element.name.local.starts_with("lm-") || doc.shadow_host(n).is_some() {
                continue;
            }
            if ui.controls.contains_key(&n) {
                continue;
            }
            let tag = element.name.local.clone();
            let label = doc.attr(n, "aria-label").or(doc.attr(n, "title")).map(str::to_owned);
            let title = label
                .clone()
                .unwrap_or_else(|| tag.trim_start_matches("lm-").to_owned());
            let children: Vec<_> = doc.children(n).collect();
            let (control, role, action) = match tag.as_str() {
                "lm-theme" => {
                    let theme = theme_name(doc.attr(n, "name").unwrap_or("dark"));
                    let label = text(doc, n, theme);
                    ui.theme_css = apply_theme_name(doc, theme);
                    ui.theme_css.push('}');
                    (Control::Theme { label }, "status", Action::Read)
                }
                "lm-icon" => {
                    let icon = Icon {
                        name: doc.attr(n, "name").map(str::to_owned),
                        letters: attr(doc, n, "letters"),
                        state: doc.attr(n, "state").map(str::to_owned),
                        progress: doc.attr(n, "progress").and_then(|p| p.trim().parse().ok()),
                    };
                    let base = label.clone().unwrap_or_default();
                    let (shown, name) = icon_text(&icon, &base);
                    let label = text(doc, n, &shown);
                    ui.part(n, n, "img", name, Action::Read);
                    ui.controls.insert(n, Control::Icon { label, base });
                    continue;
                }
                "lm-side" => {
                    let tool = attr(doc, n, "tool");
                    let pick = attr(doc, n, "pick");
                    let top = child(doc, n, "div");
                    let bottom = child(doc, n, "div");
                    let tool = text(doc, top, &tool);
                    let pick = text(doc, bottom, &pick);
                    (Control::Side { tool, pick }, "complementary", Action::Read)
                }
                "lm-tabs" => {
                    let name = doc.attr(n, "name").filter(|s| !s.is_empty()).map(str::to_owned);
                    let wanted = attr(doc, n, "selected");
                    let bar = doc.create_element(QualName::html("div"), vec![]);
                    doc.insert_before(n, bar, doc.first_child(n));
                    let caption = attr(doc, n, "title");
                    text(doc, bar, &caption);
                    let mut tabs = Vec::new();
                    for panel in children {
                        if !doc.is_html_element(panel, "lm-tab") {
                            continue;
                        }
                        let key = attr(doc, panel, "value");
                        let label = doc.attr(panel, "label").unwrap_or(&key).to_owned();
                        let button = child(doc, bar, "lm-tab-button");
                        text(doc, button, &label);
                        ui.part(button, n, "tab", label.clone(), Action::Tab(tabs.len()));
                        ui.part(panel, n, "tabpanel", label, Action::Read);
                        tabs.push(Tab { key, panel, button });
                    }
                    let selected = tabs.iter().position(|t| t.key == wanted).unwrap_or(0);
                    for (i, t) in tabs.iter().enumerate() {
                        visible(doc, t.panel, i == selected);
                        mark_selected(doc, t.button, i == selected);
                        ui.parts.get_mut(&t.button).unwrap().selected = Some(i == selected);
                    }
                    (Control::Tabs { name, tabs, selected }, "tablist", Action::Group)
                }
                "lm-api-cards" => {
                    let title = child(doc, n, "lm-cards-title");
                    let caption = attr(doc, n, "heading");
                    text(doc, title, &caption);
                    visible(doc, title, !caption.is_empty());
                    let empty = child(doc, n, "lm-cards-empty");
                    let empty_text = attr(doc, n, "empty");
                    text(doc, empty, &empty_text);
                    let rows: Vec<_> = children
                        .into_iter()
                        .filter(|&row| doc.is_html_element(row, "lm-card"))
                        .collect();
                    let only = rows.len() == 1;
                    let mut cards = Vec::new();
                    for row in rows {
                        let data = ApiCard {
                            key: attr(doc, row, "key"),
                            title: attr(doc, row, "title"),
                            documentation: doc.attr(row, "docs").map(str::to_owned),
                            parts: vec![doc.text_content(row)],
                            open: doc.attr(row, "open").map(|_| true),
                            ..Default::default()
                        };
                        doc.detach(row);
                        ui.add_card(doc, n, &mut cards, data, only);
                    }
                    visible(doc, empty, cards.is_empty() && !empty_text.is_empty());
                    let control = Control::Cards {
                        title,
                        empty,
                        empty_text,
                        cards,
                    };
                    (control, "list", Action::Group)
                }
                "lm-menu" => {
                    let target = doc.attr(n, "for").map(str::to_owned);
                    let global = doc.attr(n, "global").is_some();
                    let button = child(doc, n, "lm-menu-button");
                    text(doc, button, &title);
                    let slot = child(doc, n, "lm-menu-slot");
                    let popup = child(doc, slot, "lm-popup");
                    visible(doc, popup, false);
                    ui.part(popup, n, "menu", title.clone(), Action::Group);
                    let mut items = Vec::new();
                    for item in children {
                        if !doc.is_html_element(item, "lm-item") {
                            continue;
                        }
                        let label = doc.text_content(item);
                        ui.part(item, n, "menuitem", label, Action::Item(items.len()));
                        items.push((item, attr(doc, item, "value")));
                        doc.append_child(popup, item);
                    }
                    let control = Control::Menu {
                        popup,
                        items,
                        target,
                        global,
                    };
                    (control, "button", Action::Menu)
                }
                _ => continue,
            };
            ui.part(n, n, role, title, action);
            if action == Action::Menu {
                ui.parts.get_mut(&n).unwrap().expanded = Some(false);
            }
            ui.controls.insert(n, control);
        }
        ui.forms = forms::Forms::discover(doc);
        ui.forms.keep(doc, known.forms);
        ui.add_form_parts();
        let details: Vec<_> = doc
            .descendants(NodeId::DOCUMENT)
            .filter(|&n| doc.is_html_element(n, "details"))
            .collect();
        for d in details {
            if let Some(summary) = doc.details_summary(d) {
                let name = doc
                    .text_content(summary)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                ui.part(summary, d, "button", name, Action::Summary);
                ui.parts.get_mut(&summary).unwrap().expanded = Some(doc.is_open(d));
            }
        }
        ui
    }

    /// Whether there are controls or parts to route input to and give regions.
    pub(super) fn interactive(&self) -> bool {
        !self.controls.is_empty() || !self.parts.is_empty()
    }

    /// Opens or closes a details for this session and its summary's expanded state; an
    /// opened details closes the others of its `name` group (HTML 4.11.1). Returns the
    /// details whose state changed.
    pub(super) fn set_details_open(&mut self, doc: &mut Document, details: NodeId, open: bool) -> Vec<NodeId> {
        let mut changed = Vec::new();
        let mut set = |ui: &mut Self, doc: &mut Document, d: NodeId, open: bool| {
            doc.set_open_state(d, open);
            if let Some(summary) = doc.details_summary(d)
                && let Some(p) = ui.parts.get_mut(&summary)
            {
                p.expanded = Some(open);
            }
            changed.push(d);
        };
        set(self, doc, details, open);
        if let Some(name) = doc
            .attr(details, "name")
            .filter(|n| open && !n.is_empty())
            .map(str::to_owned)
        {
            let others: Vec<_> = doc
                .descendants(NodeId::DOCUMENT)
                .filter(|&d| {
                    d != details
                        && doc.is_html_element(d, "details")
                        && doc.attr(d, "name") == Some(name.as_str())
                        && doc.is_open(d)
                })
                .collect();
            for d in others {
                set(self, doc, d, false);
            }
        }
        changed
    }

    fn add_card(&mut self, doc: &mut Document, owner: NodeId, cards: &mut Vec<Card>, mut data: ApiCard, only: bool) {
        if data.key.is_empty() {
            data.key = data.title.clone();
        }
        let button = child(doc, owner, "lm-card-button");
        let label = text(doc, button, "");
        let detail = child(doc, owner, "lm-card-details");
        let description = text(doc, detail, "");
        let link = child(doc, detail, "lm-doc-link");
        text(doc, link, "Documentation");
        self.part(button, owner, "button", data.title.clone(), Action::Card(cards.len()));
        self.part(link, owner, "link", String::new(), Action::Link(cards.len()));
        cards.push(Card {
            button,
            label,
            detail,
            description,
            link,
            open: data.open.unwrap_or(only),
            data,
        });
        self.show_card(doc, cards.last().unwrap());
    }
    fn show_card(&mut self, doc: &mut Document, c: &Card) {
        let p = self.parts.get_mut(&c.button).unwrap();
        p.name = c.data.title.clone();
        p.expanded = Some(c.open);
        self.parts.get_mut(&c.link).unwrap().name = format!("Documentation for {}", c.data.title);
        let sign = if c.open { "−" } else { "+" };
        doc.set_text(c.label, format!("({sign}) {}", c.data.title));
        let mut description = c.data.parts.clone();
        for (label, values) in [("Used", &c.data.used_calls), ("Unused", &c.data.unused_calls)] {
            if !values.is_empty() {
                description.push(format!("{label}: {}", values.join(", ")))
            }
        }
        doc.set_text(c.description, description.join(" · "));
        visible(doc, c.detail, c.open);
        visible(
            doc,
            c.link,
            c.data.documentation.as_deref().and_then(safe_url).is_some(),
        );
    }

    /// Selects a tab. `None` when it was selected already (nothing changes, no event); otherwise
    /// the address to show, if the lm-tabs has a name.
    fn select(&mut self, doc: &mut Document, n: NodeId, index: usize) -> Option<Option<String>> {
        let Control::Tabs { name, tabs, selected } = self.controls.get_mut(&n)? else {
            return None;
        };
        let chosen = tabs.get(index)?;
        if *selected == index {
            return None;
        }
        let address = name
            .as_deref()
            .map(|name| tab_address(name, (index > 0).then_some(chosen.key.as_str())));
        *selected = index;
        for (i, t) in tabs.iter().enumerate() {
            self.parts.get_mut(&t.button).unwrap().selected = Some(i == index);
            mark_selected(doc, t.button, i == index);
            visible(doc, t.panel, i == index);
        }
        Some(address)
    }

    /// Shows the tab an address names (Back, Forward, a link or a reload): the lm-tabs whose
    /// name is the address's, the tab whose key follows it, its first tab when the key is
    /// empty or unknown. The lm-tabs changed, if any.
    pub(super) fn navigate(&mut self, doc: &mut Document, address: &str) -> Option<NodeId> {
        let (name, key) = parse_address(address);
        let (node, index) = self.controls.iter().find_map(|(&n, c)| match c {
            Control::Tabs {
                name: Some(own), tabs, ..
            } if *own == name => Some((
                n,
                tabs.iter().position(|t| !key.is_empty() && t.key == key).unwrap_or(0),
            )),
            _ => None,
        })?;
        self.select(doc, node, index).map(|_| node)
    }

    pub(super) fn set(&mut self, doc: &mut Document, n: NodeId, value: ElementData) -> bool {
        if let ElementData::Open(open) = value {
            if !doc.is_html_element(n, "details") {
                return false;
            }
            self.set_details_open(doc, n, open);
            return true;
        }
        let Some(control) = self.controls.get_mut(&n) else {
            return false;
        };
        match (control, value) {
            (Control::Theme { label }, ElementData::Theme(theme)) => {
                let name = theme_name(&theme.name);
                doc.set_text(*label, name.to_owned());
                self.theme_css = apply_theme_name(doc, name);
                for (key, value) in theme.properties {
                    if !key.starts_with("--")
                        || key.len() < 3
                        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    {
                        continue;
                    }
                    let css = match value {
                        ThemeValue::Color([r, g, b, a]) => format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
                        ThemeValue::Pixels(v) if v.is_finite() => format!("{v}px"),
                        ThemeValue::Number(v) if v.is_finite() => v.to_string(),
                        ThemeValue::Text(s) => css_string(&s),
                        _ => continue,
                    };
                    self.theme_css.push_str(&format!("{key}:{css};"));
                }
                self.theme_css.push('}');
            }
            (Control::Tabs { tabs, .. }, ElementData::SelectTab(key)) => {
                let Some(index) = tabs.iter().position(|t| t.key == key) else {
                    return false;
                };
                if self.select(doc, n, index).is_none() {
                    return false;
                }
            }
            (Control::Cards { .. }, ElementData::ApiCards(data)) => {
                let Some(Control::Cards {
                    title,
                    empty,
                    empty_text,
                    cards,
                }) = self.controls.remove(&n)
                else {
                    unreachable!("matched above")
                };
                if let Some(t) = &data.title
                    && let Some(line) = doc.first_child(title)
                {
                    doc.set_text(line, t.clone());
                }
                let shown = !doc.text_content(title).is_empty();
                visible(doc, title, shown);
                let empty_text = data.empty.clone().unwrap_or(empty_text);
                if let Some(line) = doc.first_child(empty) {
                    doc.set_text(line, empty_text.clone());
                }
                visible(doc, empty, data.cards.is_empty() && !empty_text.is_empty());
                let mut rows = cards;
                let count = data.cards.len();
                let only = count == 1;
                for (i, mut data) in data.cards.into_iter().enumerate() {
                    if data.key.is_empty() {
                        data.key = data.title.clone();
                    }
                    if let Some(c) = rows.get_mut(i) {
                        c.open = match data.open {
                            Some(open) => open,
                            None if c.data.key == data.key => c.open,
                            None => only,
                        };
                        c.data = data;
                        visible(doc, c.button, true);
                        let c = c.clone();
                        self.show_card(doc, &c);
                    } else {
                        self.add_card(doc, n, &mut rows, data, only)
                    }
                }
                for c in &rows[count..] {
                    visible(doc, c.button, false);
                    visible(doc, c.detail, false)
                }
                self.controls.insert(
                    n,
                    Control::Cards {
                        title,
                        empty,
                        empty_text,
                        cards: rows,
                    },
                );
            }
            (Control::Side { tool, pick }, ElementData::Side { tool: a, pick: b }) => {
                doc.set_text(*tool, a);
                doc.set_text(*pick, b);
            }
            (Control::Icon { label, base }, ElementData::Icon(icon)) => {
                let (shown, name) = icon_text(&icon, base);
                doc.set_text(*label, shown);
                self.parts.get_mut(&n).unwrap().name = name;
            }
            _ => return false,
        }
        true
    }

    pub(super) fn overlay(&self) -> Option<(NodeId, f32, f32)> {
        self.open.as_ref().map(|m| (m.popup, m.x, m.y))
    }
    /// The accessible regions of `b` and its descendants, each with when its box was painted;
    /// `placed` maps a box's canvas coordinates through the transforms around it.
    fn regions(
        &mut self,
        b: &BoxFragment,
        at: (f32, f32),
        placed: Affine,
        (moved, painted): (Scrolled, &mut Painted),
        out: &mut Vec<(usize, AccessibleRegion)>,
    ) {
        if painted.visited >= lhtml_display_list::MAX_ITEMS {
            return;
        }
        let ((x, y), moved) = moved.enter(b, at);
        let placed = b.transform_at(x, y).map_or(placed, |own| placed.then(&own));
        if let Some(n) = b.node
            && b.style.visibility == lhtml_css::properties::Visibility::Visible
        {
            painted.visited += 1;
            if let Some(p) = self.parts.get(&n) {
                // a node's boxes are painted in their order
                let own = painted.boxes.get_mut(&n).and_then(|boxes| boxes.pop_front());
                // what is not painted lies under all that is
                let (rank, r) = own.map_or_else(
                    || (0, placed.bounds(b.border_box().translate(x, y))),
                    |(rank, own)| (rank + 1, own.seen),
                );
                if b.scroll_thumb.is_some()
                    && self.forms.list_box(n)
                    && let Some((_, own)) = own
                {
                    let border = b.border_box();
                    self.bars
                        .extend(list::Bar::of(b, n, own.border.x - border.x, own.border.y - border.y));
                }
                let mut name = region_name(&p.name);
                if self.name_bytes + name.len() > lhtml_display_list::MAX_NAMES_BYTES {
                    name = "";
                }
                self.name_bytes += name.len();
                self.stops.push(n);
                let region = AccessibleRegion {
                    node: n.index() as u32,
                    role: p.role.into(),
                    name: name.to_owned(),
                    bounds: Rect::new(
                        lhtml_css::clamp_length(r.x),
                        lhtml_css::clamp_length(r.y),
                        r.width,
                        r.height,
                    ),
                    focused: self.focus == Some(n),
                    selected: p.selected,
                    expanded: p.expanded,
                };
                out.push((rank, region));
            }
        }
        let (sx, sy) = b.scroll_offset;
        let origin = (x + b.content.x - sx, y + b.content.y - sy);
        self.children_regions(&b.children, origin, placed, (moved, painted), out);
    }
    fn children_regions(
        &mut self,
        children: &[Fragment],
        (x, y): (f32, f32),
        placed: Affine,
        (moved, painted): (Scrolled, &mut Painted),
        out: &mut Vec<(usize, AccessibleRegion)>,
    ) {
        for f in children {
            match f {
                Fragment::Box(b) => self.regions(b, (x, y), placed, (moved, painted), out),
                Fragment::Line(l) => {
                    let at = (x + l.rect.x, y + l.rect.y);
                    self.children_regions(&l.children, at, placed, (moved, painted), out)
                }
                Fragment::Text(t) => {
                    if let Some(n) = t.node
                        && t.style.visibility == lhtml_css::properties::Visibility::Visible
                        && painted.visited < lhtml_display_list::MAX_ITEMS
                    {
                        painted.visited += 1;
                        if self.focus == Some(n) && self.forms.caret(n).is_some() {
                            let line = t.rect.translate(x, y);
                            let at = |g: f32| placed.apply(line.x + g, line.y).0;
                            let glyphs = t.glyphs.iter().map(|g| (g.cluster, at(g.x))).collect();
                            self.runs.push((placed.bounds(line), t.text.clone(), glyphs));
                        }
                    }
                }
            }
        }
    }
}

/// Whether a region lies under one that comes before it. The last region that holds a point is to
/// be the one seen there; while the order of the document gives that, it stays.
fn painted_out_of_order(regions: &[(usize, AccessibleRegion)]) -> bool {
    /// Enough for any page but one of controls inside controls, which is sorted then.
    const MAX_PAIRS: usize = 1 << 17;
    if regions.is_sorted_by_key(|(rank, _)| *rank) {
        return false;
    }
    let mut down: Vec<_> = (0..regions.len()).collect();
    down.sort_by(|&a, &b| regions[a].1.bounds.y.total_cmp(&regions[b].1.bounds.y));
    let mut pairs = 0;
    for (at, &i) in down.iter().enumerate() {
        let (rank, a) = (regions[i].0, &regions[i].1.bounds);
        for &j in &down[at + 1..] {
            let (other, b) = (regions[j].0, &regions[j].1.bounds);
            if b.y >= a.y + a.height {
                break;
            }
            pairs += 1;
            let meet = a.x < b.x + b.width && b.x < a.x + a.width && b.height > 0.;
            if pairs > MAX_PAIRS || meet && (i < j) != (rank < other) {
                return true;
            }
        }
    }
    false
}

/// The boxes of the parts as painted, each with its turn, while the regions are made.
#[derive(Default)]
struct Painted {
    boxes: HashMap<NodeId, std::collections::VecDeque<(usize, lhtml_paint::PaintedBox)>>,
    visited: usize,
}

fn css_string(value: &str) -> String {
    use std::fmt::Write;
    let mut css = String::from("\"");
    for c in value.chars() {
        if c.is_control() || matches!(c, '"' | '\\') {
            let _ = write!(css, "\\{:x} ", c as u32);
        } else {
            css.push(c)
        }
    }
    css.push('"');
    css
}

/// The rule for a theme's name: one of the five names exactly, otherwise dark.
fn theme_name(name: &str) -> &'static str {
    ["dark", "paper", "light", "graphite", "midnight"]
        .into_iter()
        .find(|t| *t == name)
        .unwrap_or("dark")
}

fn apply_theme_name(doc: &mut Document, theme: &'static str) -> String {
    let light = matches!(theme, "paper" | "light");
    let base = if light { "light" } else { "dark" };
    let variables = format!(":root {{--lm-theme:{theme};--lm-base:{base};");
    let Some(body) = doc.body() else { return variables };
    doc.set_attribute(body, "data-theme", theme);
    let mut classes: Vec<_> = attr(doc, body, "class")
        .split_ascii_whitespace()
        .filter(|s| *s != "light")
        .map(str::to_owned)
        .collect();
    if light {
        classes.push("light".into())
    }
    doc.set_attribute(body, "class", classes.join(" "));
    variables
}

/// A menu's slot has zero flow height. Lift its popup for both painting and hit testing,
/// leaving the retained layout in its original coordinate system for the next update. The
/// popup is kept inside the part of the document on screen: the viewport at the host's scroll
/// offset.
pub(super) fn paint(
    ui: &mut Elements,
    styles: &lhtml_css::StyleMap,
    tree: &mut lhtml_layout::FragmentTree,
    text: &dyn lhtml_text::TextSystem,
    backgrounds: &[Option<lhtml_layout::ImageInfo>],
) -> (lhtml_display_list::DisplayList, Vec<lhtml_paint::LimitReached>) {
    use lhtml_display_list::{BorderStyle, Color, DisplayItem, MAX_ITEMS, Sides};
    ui.place_bars(tree, styles);
    let mut path = Vec::new();
    let mut original = None;
    let mut popup = None;
    if let Some((n, x, y)) = ui.overlay()
        && let Some(root) = tree.root.as_mut()
        && let Some(mut b) = detach(std::sync::Arc::make_mut(&mut root.children), n, &mut path)
    {
        let bounds = b.border_box();
        original = Some(b.content);
        let offset = |v: f32| if v.is_finite() { v.max(0.) } else { 0. };
        let (sx, sy) = (offset(ui.scroll.0), offset(ui.scroll.1));
        let left = x.clamp(sx, sx + (tree.viewport.width - bounds.width).max(0.));
        let top = y.clamp(sy, sy + (tree.viewport.height - bounds.height).max(0.));
        b.content.x += left - bounds.x;
        b.content.y += top - bounds.y;
        popup = Some(b);
    }
    let (mut list, limits, hits) = lhtml_paint::paint_with_hits(tree, text, popup.as_ref(), backgrounds);
    ui.hits = hits;
    if ui.interactive() {
        ui.stops.clear();
        ui.bars.clear();
        ui.runs.clear();
        ui.name_bytes = 0;
        let mut painted = Painted::default();
        for (rank, own) in ui.hits.boxes().enumerate() {
            if ui.parts.contains_key(&own.node) {
                painted.boxes.entry(own.node).or_default().push_back((rank, own));
            }
        }
        let mut regions = Vec::new();
        for b in tree.root.iter().chain(popup.iter()) {
            ui.regions(
                b,
                tree.page_origin(),
                Affine::IDENTITY,
                (Scrolled::page(tree), &mut painted),
                &mut regions,
            );
        }
        if painted_out_of_order(&regions) {
            regions.sort_by_key(|(rank, _)| *rank);
        }
        list.accessibility.extend(regions.into_iter().map(|(_, region)| region));
        if let Some(rect) = ui.caret_rect()
            && list.items.len() < MAX_ITEMS
        {
            list.items.push(DisplayItem::Rect {
                rect: Rect::new(
                    lhtml_css::clamp_length(rect.x),
                    lhtml_css::clamp_length(rect.y),
                    1.,
                    rect.height,
                ),
                color: Color::rgba(0, 0, 0, 255),
                radii: None,
            });
        }
        if let Some(region) = list.accessibility.iter().find(|r| r.focused) {
            // Base selects draw their focus indicator through CSS.
            let css_focus = ui
                .focus
                .is_some_and(|n| styles.base_select(n) || (ui.forms.list_box(n) && styles.in_base_list(n)));
            if !css_focus && list.items.len() < MAX_ITEMS {
                list.items.push(DisplayItem::Border {
                    rect: region.bounds,
                    widths: Sides::all(1.0),
                    styles: Sides::all(BorderStyle::Solid),
                    colors: Sides::all(Color::rgba(55, 120, 210, 255)),
                    radii: None,
                });
            }
        } else {
            ui.focus = None;
        }
    }
    // a list that needs nothing of 0.3 (form controls' roles, scroll frames, sticky
    // items) stays 0.2, so readers of 0.2 still read every page without them
    list.version = list.least_version();
    if let (Some(mut popup), Some(original), Some(root)) = (popup, original, tree.root.as_mut()) {
        popup.content = original;
        let (slot, parents) = path.split_last().unwrap();
        let mut children = std::sync::Arc::make_mut(&mut root.children);
        for &index in parents {
            children = match &mut children[index] {
                Fragment::Box(b) => std::sync::Arc::make_mut(&mut b.children),
                Fragment::Line(l) => &mut l.children,
                Fragment::Text(_) => unreachable!("a popup ancestor holds children"),
            };
        }
        children.insert(*slot, Fragment::Box(popup));
    }
    (list, limits)
}

fn detach(children: &mut Vec<Fragment>, node: NodeId, path: &mut Vec<usize>) -> Option<BoxFragment> {
    for i in 0..children.len() {
        path.push(i);
        if matches!(&children[i], Fragment::Box(b) if b.node==Some(node))
            && let Fragment::Box(b) = children.remove(i)
        {
            return Some(b);
        }
        let popup = match &mut children[i] {
            Fragment::Box(b) => detach(std::sync::Arc::make_mut(&mut b.children), node, path),
            Fragment::Line(l) => detach(&mut l.children, node, path),
            _ => None,
        };
        if popup.is_some() {
            return popup;
        }
        path.pop();
    }
    None
}
