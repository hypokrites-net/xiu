//! The page of a folder tab, written from what the explorer knows. All that comes from a place goes through [`plain`]
//! and [`safe`]: a name is text and nothing else.
use super::explorer::*;
use super::icons::icon;
use super::jobs::{Answer, Clash, End};
use super::names::{Sort, plain, sort, sort_words};
use super::pointer::*;
use super::source::*;
use super::view::*;
use crate::page::own::{ENTER, INK, PRESS, QUIET};
use crate::window::html::{Colours, colours};
use std::fmt::Write;
use xiu_core::stamp::{civil_from_days, local_offset};

/// So much of a text is laid out.
const SHOWN: usize = 200_000;
const LINES: usize = 4000;

/// Around what changes while somebody types and goes about: the values of the fields and what has the keys. The page is
/// not written anew for them alone. [`safe`] lets none through.
const MARK: char = '\u{2}';

/// The page from its [`template`].
pub(crate) fn filled(template: &str, x: &Explorer) -> String {
    let mut out = String::with_capacity(template.len());
    for (at, piece) in template.split(MARK).enumerate() {
        match (at % 2, piece.split_at_checked(1)) {
            (0, _) => out += piece,
            (_, Some(("f", id))) if id == x.focus => out += " autofocus",
            (_, Some(("v", id))) => out += &safe(x.fields.get(id).map_or("", String::as_str)),
            _ => {}
        }
    }
    out
}

/// For the text of an element and for the value of an attribute.
pub(crate) fn safe(words: &str) -> String {
    let mut out = String::with_capacity(words.len());
    for c in words.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

fn name(bytes: &[u8]) -> String {
    safe(&plain(bytes))
}

pub(crate) fn size_words(size: u64) -> String {
    let mut value = size as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB", "PB"] {
        if value < 1000. {
            break;
        }
        value /= 1024.;
        unit = next;
    }
    match unit {
        "B" => format!("{size} B"),
        _ if value < 9.95 => format!("{value:.1} {unit}"),
        _ => format!("{value:.0} {unit}"),
    }
}

/// `now` and `time` in seconds since 1970, `offset` those that this place is before them. `plain` has no "Today".
fn time_words(time: i64, now: i64, offset: i64, plain: bool) -> String {
    let local = time.saturating_add(offset);
    let day = local.div_euclid(86_400);
    let minutes = local.rem_euclid(86_400) / 60;
    let clock = format!("{:02}:{:02}", minutes / 60, minutes % 60);
    let today = now.saturating_add(offset).div_euclid(86_400);
    match today - day {
        0 if !plain => format!("Today {clock}"),
        1 if !plain => format!("Yesterday {clock}"),
        // Far outside of what a calendar has it is no date.
        _ if !(-800_000..3_000_000).contains(&day) => "Unknown".into(),
        _ => {
            let (year, month, day) = civil_from_days(day);
            format!("{year:04}-{month:02}-{day:02} {clock}")
        }
    }
}

fn size_of(entry: &Entry) -> String {
    entry.size.map(size_words).unwrap_or_default()
}

/// `rwxr-xr-x`, and the number that people type.
fn rights_words(rights: u32) -> String {
    let letters = "rwxrwxrwx".chars().enumerate();
    let words: String = letters
        .map(|(at, c)| if rights & (0o400 >> at) != 0 { c } else { '-' })
        .collect();
    format!("{words} ({:o})", rights & 0o7777)
}

fn sign(entry: &Entry, drive: bool) -> &'static str {
    match sort(entry) {
        Sort::Folder if drive => "drive",
        Sort::Folder => "folder",
        Sort::Link => "link",
        Sort::Program | Sort::Other => "program",
        Sort::Page => "page",
        Sort::Picture => "picture",
        Sort::Text | Sort::File => "document",
    }
}

/// The address of the bytes themselves, for the page.
pub(crate) fn picture(end: &str, bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let kind = match end {
        "png" => "png",
        "gif" => "gif",
        "svg" => "svg+xml",
        _ => "jpeg",
    };
    let mut out = format!("data:image/{kind};base64,");
    out.reserve(bytes.len() / 3 * 4 + 4);
    for three in bytes.chunks(3) {
        let all =
            three.iter().fold(0u32, |all, b| all << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for at in 0..4 {
            out.push(match at <= three.len() {
                true => char::from(LETTERS[(all >> (18 - 6 * at)) as usize & 63]),
                false => '=',
            });
        }
    }
    out
}

/// The text of a file with its lines, and nothing hidden in them.
fn text(words: &str) -> String {
    let mut out = String::new();
    let mut whole = true;
    'all: for (at, line) in words.lines().enumerate() {
        if at == LINES {
            whole = false;
            break;
        }
        for (at, piece) in line.split('\t').enumerate() {
            if at > 0 {
                out += "    ";
            }
            // Spaces are no trick in a text. Only what cannot be seen is told.
            for (at, word) in piece.split(' ').enumerate() {
                if at > 0 {
                    out.push(' ');
                }
                // `plain` shortens what is longer than a name, and what it tells is longer than what was there. One
                // line can be the whole file.
                let mut rest = word;
                while !rest.is_empty() {
                    let end = rest.char_indices().nth(30).map_or(rest.len(), |(at, _)| at);
                    out += &name(&rest.as_bytes()[..end]);
                    rest = &rest[end..];
                    if out.len() > SHOWN {
                        break;
                    }
                }
                if out.len() > SHOWN {
                    whole = false;
                    break 'all;
                }
            }
        }
        out.push('\n');
    }
    if !whole {
        out += "\n[There is more of it than is shown here.]";
    }
    out
}

// Logical pixels. The outer boxes belong to pointer.rs. These are the measurements
// of the ink inside them, including the two corner sizes of the folder theme.
const RADIUS: u32 = 6;
const PLATE_RADIUS: u32 = 10;
const HAIR: u32 = 1;
const RING: u32 = 2;
const GUTTER: u32 = 6;
const GAP: u32 = 4;
const PAD: u32 = 8;
const INSET: u32 = 12;
const TOOL: u32 = 32;
const SIGN: u32 = 18;
const ARROW: u32 = 12;
const GRIP: f32 = 5.;
const SCROLL: f32 = 14.;
const INDENT: f32 = 16.;
const MIN_NAME: f32 = 180.;
const SEARCH: u32 = 200;
const TEXT: u32 = 13;
const LEADING: u32 = 18;
const SMALL: u32 = 11;
const CAPTION: u32 = 12;
const LARGE_CAPTION: u32 = 14;
const LABEL_PAD: u32 = 4;
const LABEL_Y: u32 = 2;
const CAPTION_LINE: u32 = CAPTION + LABEL_Y;
const LARGE_LINE: u32 = LARGE_CAPTION + LABEL_Y;
const CAPTION_HEIGHT: u32 = 2 * (CAPTION_LINE + LABEL_Y);
const LARGE_HEIGHT: u32 = 2 * (LARGE_LINE + LABEL_Y);
const RESIZE: f32 = 6.;
const COLUMN_BAR: f32 = 16.;
const DETAILS_EXTRA: f32 = 60.;
const DETAILS_SIGN: u32 = 64;
const DETAILS_PAD: u32 = 16;
const MESSAGE_PAD: u32 = 24;
const PROGRESS: u32 = 120;
const TASK_GAP: u32 = 10;
const CODE_LINE: u32 = 19;
const DISABLED: f32 = 0.45;
const DIALOG_PAD: u32 = 18;
const DIALOG_TITLE: u32 = 15;
const TITLE_LINE: u32 = 20;
const BUTTON_PAD: u32 = 14;
const DETAILS_TITLE: u32 = 16;
/// The columns of the rights and of the ending. Their borders stay where they are.
const RIGHTS: f32 = 130.;
const ENDING: f32 = 80.;

/// Mouse-down is visual only. Leave the click with the window and the focus
/// where it was, including when the press is subsequently cancelled.
pub(super) fn control_at(
    page: &mut dyn crate::page::input::Interactive,
    event: Event,
    point: [f32; 2],
) -> (Option<String>, bool) {
    let press = page.press_at(point);
    let changed = match event {
        Event::Down { secondary: false } => page.paint_held(Some(point)),
        Event::Up | Event::Cancel => page.paint_held(None),
        _ => false,
    };
    (press, changed)
}

// Budget a full em per character so even wide faces fit. Only shorten the
// visible caption, before HTML escaping, and never split a grapheme.
fn caption(raw: &[u8], width: f32, font: u32) -> String {
    let words = plain(raw);
    let ems = (width as u32).saturating_sub(2 * (GUTTER + LABEL_PAD)) / font;
    let line = ems.max(1) as usize;
    let letters: Vec<_> = xiu_core::text::cells(&words).map(|(_, g, _)| g).collect();
    if letters.len() <= line * 2 {
        return safe(&words);
    }
    let start = letters[..line - 1].concat();
    let end = letters[letters.len() - line..].concat();
    format!("{}…<br>{}", safe(start.trim_end()), safe(end.trim_start()))
}

fn style(c: &Colours, contrast: bool) -> String {
    let Colours {
        ground,
        panel,
        edge,
        ink,
        quiet,
        mark,
        on_mark,
    } = c;
    // Blend towards the theme's foreground in either colour scheme. In high
    // contrast keep separators at full strength and text on its own ground.
    let mix = |over: &str, percent: u8| format!("color-mix(in srgb,{over} {percent}%,{ground})");
    let rule = if contrast {
        edge.to_string()
    } else {
        mix(edge, 42)
    };
    let band = mix(ink, 4);
    let hover = mix(ink, 9);
    let pressed = mix(ink, 18);
    let inactive = mix(ink, 16);
    let current = format!("color-mix(in srgb,{mark} 20%,{panel})");
    let plate = mix(mark, 30);
    let segment = mix(ink, 14);
    let search_text = PAD + SIGN + GAP;
    let tri_pad = (SIGN - ARROW) / 2;
    let header_pad = LINE as u32 - LEADING;
    let field_gap = GAP + SIGN;
    let search_top = (LINE - SIGN as f32) / 2.;
    // Each resize grip already occupies the leading edge of its column.
    let head_pad = PAD as f32 - GRIP;
    format!(
        "*{{box-sizing:border-box}}\
        body{{margin:0;background:{ground};color:{ink};font:{TEXT}px/{LEADING}px 'Segoe UI','Noto Sans',sans-serif;overflow:hidden}}\
        button{{border:0;margin:0;padding:0;background:transparent;color:{ink};font:inherit;text-align:left;cursor:default}}\
        button:focus,input:focus{{outline:{RING}px solid {mark}}}\
        input{{height:{LINE}px;padding:0 {PAD}px;border:{HAIR}px solid {edge};background:{panel};color:{ink};font:inherit;min-width:0}}\
        .a{{position:absolute;overflow:hidden}}\
        .s{{position:absolute;overflow:auto}}\
        .t{{display:flex;align-items:center;justify-content:center;height:{TOOL}px;min-width:{TOOL}px;border-radius:{RADIUS}px}}\
        .t.on,.t.look{{background:{segment}}}\
        .t:hover,.w:hover,.head button:hover{{background:{hover}}}\
        .t.on:hover,.t.look:hover,.t:active,.w:active,.head button:active,.t[data-held=yes],.w[data-held=yes],.head [data-held=yes]{{background:{pressed}}}\
        .t.on:active,.t.on[data-held=yes],.t.look:active,.t.look[data-held=yes]{{background:{plate}}}\
        .t.off{{color:{quiet};opacity:{DISABLED}}}\
        .t.off:hover{{background:transparent}}\
        #tools{{display:flex;gap:{GAP}px;align-items:center;padding:0 {PAD}px;border-bottom:{HAIR}px solid {rule}}}\
        .views{{display:flex;gap:{GAP}px;margin:0 {PAD}px;background:{band};border-radius:{RADIUS}px}}\
        .warning{{display:flex;gap:{GAP}px}}\
        #tools .gap{{flex:1 1 0}}\
        .find{{position:relative;flex:0 1 {SEARCH}px;min-width:0}}\
        .find.idle{{margin-right:{field_gap}px}}\
        #filter{{width:100%;border-radius:{PLATE_RADIUS}px;padding-left:{search_text}px;border-color:{rule}}}\
        .find svg{{position:absolute;left:{PAD}px;top:{search_top}px;pointer-events:none}}\
        #side{{background:{panel};border-right:{HAIR}px solid {rule}}}\
        .h{{display:block;height:{LINE}px;padding:{header_pad}px {INSET}px 0;color:{quiet};font-size:{SMALL}px;font-weight:600}}\
        .f{{position:relative;display:flex;align-items:center;gap:{PAD}px;width:100%;height:{ROW}px;padding:0 {INSET}px;white-space:nowrap;overflow:hidden}}\
        .f svg{{flex:0 0 {SIGN}px}}\
        .f .place{{flex:1 1 0;min-width:0;overflow:hidden;text-overflow:ellipsis}}\
        .line{{border-top:{RING}px solid {mark}}}\
        .r{{position:absolute;left:0;display:flex;align-items:center;height:{ROW}px;white-space:nowrap;overflow:hidden}}\
        .r,.f{{z-index:0}}\
        .band{{position:absolute;z-index:-1;left:{GUTTER}px;right:{GUTTER}px;top:{HAIR}px;bottom:{HAIR}px;pointer-events:none;border-radius:{RADIUS}px}}\
        .odd .band{{background:{band}}}\
        .f:hover .band,.r:hover .band,.i:hover .badge,.i:hover .caption{{background:{hover}}}\
        .f.here .band{{background:{current}}}\
        .f.here:hover .band{{background:{plate}}}\
        .f:active .band,.r:active .band,.i:active .badge,.i:active .caption{{background:{pressed}}}\
        .r.c .band,.i.c .caption{{background:{mark}}}\
        .r.c span,.i.c .caption{{color:{on_mark}}}\
        .i.c .badge{{background:{plate}}}\
        .r.dim .band,.i.dim .caption{{background:{inactive}}}\
        .i.dim .badge{{background:{hover}}}\
        .r:focus,.i:focus,.f:focus{{outline:none}}\
        .r:focus .band,.i:focus .badge,.f:focus .band{{border:{RING}px solid {mark}}}\
        .r.c:focus .band,.i.c:focus .badge,.r.dim:focus .band,.i.dim:focus .badge{{border-color:transparent}}\
        .into,.into:focus{{outline:{RING}px solid {mark};outline-offset:-{RING}px}}\
        .column{{padding:0 {INSET}px}}\
        .n{{flex:1 1 0;min-width:0;overflow:hidden;text-overflow:ellipsis;padding-left:{GUTTER}px}}\
        .d{{flex:0 0 auto;overflow:hidden;text-overflow:ellipsis;padding:0 {PAD}px;color:{quiet}}}\
        .d:last-child{{padding-right:{INSET}px}}\
        .m{{text-align:right}}\
        .tri{{flex:0 0 {SIGN}px;height:{SIGN}px;padding:{tri_pad}px}}\
        .i{{position:absolute;display:flex;flex-direction:column;align-items:center;padding:{GUTTER}px;gap:{GAP}px;text-align:center;overflow:hidden;font-size:{CAPTION}px;line-height:{CAPTION_LINE}px}}\
        .badge{{display:flex;align-items:center;justify-content:center;flex:none;border-radius:{PLATE_RADIUS}px}}\
        .caption{{flex:none;max-width:100%;max-height:{CAPTION_HEIGHT}px;padding:{LABEL_Y}px {LABEL_PAD}px;border-radius:{RADIUS}px;overflow:hidden;word-break:break-all;text-wrap:balance}}\
        .big{{font-size:{LARGE_CAPTION}px;line-height:{LARGE_LINE}px}}\
        .big .caption{{max-height:{LARGE_HEIGHT}px}}\
        .columns{{border-right:{HAIR}px solid {rule}}}\
        .head{{display:flex;align-items:center;border-bottom:{HAIR}px solid {rule};background:{ground}}}\
        .head button{{display:flex;align-items:center;gap:{GAP}px;height:{ROW}px;padding:0 {PAD}px;color:{quiet};font-size:{SMALL}px;white-space:nowrap;overflow:hidden}}\
        .head .e+button{{padding-left:{head_pad}px}}\
        .head .m{{justify-content:flex-end}}\
        .head button span{{min-width:0;overflow:hidden;text-overflow:ellipsis}}\
        .head button svg{{flex:none}}\
        .head .e{{flex:0 0 {GRIP}px;height:{ROW}px;padding:{GAP}px 0;cursor:col-resize}}\
        .e span{{display:block;height:100%;border-left:{HAIR}px solid {rule}}}\
        .foot{{color:{quiet};font-size:{SMALL}px;line-height:{LINE}px;border-top:{HAIR}px solid {rule};padding:0 {INSET}px;white-space:nowrap}}\
        .way{{display:flex;align-items:center;border-top:{HAIR}px solid {rule};white-space:nowrap}}\
        .way svg{{flex:0 0 {ARROW}px}}\
        .w{{flex:0 1 auto;min-width:{LINE}px;height:{ROW}px;padding:{tri_pad}px {GUTTER}px;border-radius:{RADIUS}px;border:{HAIR}px solid transparent;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}}\
        .way .folded{{flex:0 0 {LINE}px;text-align:center}}\
        .way .current{{font-weight:600}}\
        .task{{display:flex;align-items:center;gap:{TASK_GAP}px;height:{TASK}px;padding:0 {PAD}px 0 {INSET}px;border-top:{HAIR}px solid {rule};background:{panel};white-space:nowrap}}\
        .bar{{flex:0 0 {PROGRESS}px;height:{GUTTER}px;background:{edge}}}\
        .bar b{{display:block;height:{GUTTER}px;background:{mark}}}\
        .menu,.ask{{position:absolute;background:{panel};border:{HAIR}px solid {edge};padding:{GAP}px}}\
        .menu button{{display:flex;width:100%;height:{MENU_ROW}px;align-items:center;gap:{MESSAGE_PAD}px;padding:0 {INSET}px;white-space:nowrap}}\
        .menu button:hover,.menu .c{{background:{mark};color:{on_mark}}}\
        .menu button:hover i{{color:{on_mark}}}\
        .menu i,.quiet{{color:{quiet};font-style:normal}}\
        .menu .c i{{color:{on_mark}}}\
        .ask{{padding:{DIALOG_PAD}px}}\
        .ask h1{{font-size:{DIALOG_TITLE}px;line-height:{TITLE_LINE}px;margin:0 0 {PAD}px;font-weight:600;overflow-wrap:anywhere}}\
        .ask p{{margin:0 0 {PAD}px;overflow-wrap:anywhere}}\
        .ask input{{width:100%;height:{TOOL}px}}\
        .ask .go{{display:flex;flex-wrap:wrap;gap:{PAD}px;margin-top:{INSET}px}}\
        .ask .go button,.no{{height:{TOOL}px;padding:0 {BUTTON_PAD}px;border:{HAIR}px solid {edge};background:{ground}}}\
        .ask .go button:hover{{background:{mark};color:{on_mark}}}\
        .wrong{{font-weight:600}}\
        #look{{background:{ground}}}\
        pre{{margin:0;padding:{INSET}px {DETAILS_PAD}px;font:{TEXT}px/{CODE_LINE}px 'Cascadia Mono','Noto Sans Mono',monospace;white-space:pre-wrap;overflow-wrap:anywhere}}\
        .frame{{position:absolute;border:{HAIR}px solid {mark}}}\
        .gh{{position:absolute;left:0;height:{ROW}px;padding:0 {INSET}px;border-bottom:{HAIR}px solid {rule};color:{quiet};font-size:{SMALL}px;font-weight:600;line-height:{ROW}px;white-space:nowrap;overflow:hidden}}\
        .gh span{{font-weight:400}}\
        .fact{{flex:none;color:{quiet};font-size:{SMALL}px;line-height:{CAPTION}px}}\
        .fl{{margin-bottom:{GUTTER}px}}\
        #info{{background:{panel};border-left:{HAIR}px solid {rule};padding:{DETAILS_PAD}px;overflow-wrap:anywhere}}\
        #info p{{margin:0 0 {GAP}px}}\
        .note{{padding:{MESSAGE_PAD}px;color:{quiet}}}"
    )
}

/// A box of the page that stands where the numbers say.
fn at(area: Area) -> String {
    format!(
        "left:{:.0}px;top:{:.0}px;width:{:.0}px;height:{:.0}px",
        area.x, area.y, area.w, area.h
    )
}

struct Page<'a> {
    x: &'a Explorer,
    common: &'a Common,
    colours: Colours,
    now: i64,
}

impl Page<'_> {
    fn when(&self, entry: &Entry) -> String {
        let plain = self.common.plain_dates;
        let words = |time| time_words(time, self.now, i64::from(local_offset(time)), plain);
        entry.time.map(words).unwrap_or_default()
    }

    /// A border that the mouse moves.
    fn border(press: &str, area: Area) -> String {
        format!(
            "<span class=a {PRESS}='{press}' style='{};cursor:col-resize'></span>",
            at(area)
        )
    }

    /// What has the keys is set by [`filled`].
    fn focus(&self, id: &str) -> String {
        format!("{MARK}f{id}{MARK}")
    }

    fn icon(&self, name: &str, size: u32) -> String {
        icon(name, size, self.colours.ink)
    }

    fn arrow(&self, direction: &str) -> String {
        icon(direction, ARROW, self.colours.quiet)
    }

    fn tool(&self, press: &str, sign: &str, label: &str, class: &str) -> String {
        let id = format!("b-{press}");
        let off = if class == "off" { " disabled" } else { "" };
        let label = match class {
            "on" => format!("{label}, chosen"),
            _ => label.into(),
        };
        format!(
            "<button type=button id='{id}' class='t {class}' data-held=no {PRESS}='{press}' aria-label='{label}'{off}{}>{}</button>",
            self.focus(&id),
            self.icon(sign, SIGN)
        )
    }

    fn field(&self, id: &'static str, label: &str, enter: &str, width: &str) -> String {
        let kind = if id == "password" { "password" } else { "text" };
        format!(
            "<input type={kind} id={id} aria-label='{label}' placeholder='{label}' value='{MARK}v{id}{MARK}' style='{width}' {ENTER}='{enter}'{}>",
            self.focus(id)
        )
    }

    fn tools(&self) -> String {
        let x = self.x;
        let view = x.view();
        let narrow = x.size[0] < NARROW;
        let off = |can: bool| if can { "" } else { "off" };
        let mut out = format!(
            "<div id=tools class=a style='{}'>",
            at(Area {
                w: x.size[0],
                h: TOOLS,
                ..Area::default()
            })
        );
        if !narrow {
            let on = if self.common.side_hidden { "" } else { "on" };
            out += &self.tool("side", "side", "Side list", on);
        }
        out += &self.tool("back", "back", "Back", off(view.can_back()));
        out += &self.tool("forward", "forward", "Forward", off(view.can_forward()));
        let looks = [
            (Look::Icons, "icons", "Icons"),
            (Look::List, "list", "List"),
            (Look::Columns, "columns", "Columns"),
            (Look::Gallery, "gallery", "Gallery"),
        ];
        if narrow {
            let now = looks.iter().find(|(look, ..)| *look == view.how.look);
            out += &self.tool("look-menu", now.unwrap().1, "View", "look");
        } else {
            out += "<div role=group aria-label=View class=views>";
            for (look, press, label) in looks {
                let on = if look == view.how.look { "on" } else { "" };
                out += &self.tool(press, press, label, on);
            }
            out += "</div>";
        }
        out += &self.tool("sort-menu", "sort", "Sort", "");
        if !narrow {
            out += &self.tool("new-folder", "new-folder", "New folder", "");
            out += &self.tool("share-menu", "share", "Pass on", "");
            let on = if x.halves.len() == 2 { "on" } else { "" };
            out += &self.tool("divide", "divide", "Two folders", on);
        }
        out += &self.tool("more-menu", "more", "More", "");
        out += "<div class=gap></div>";
        if view.link.at.not_secret() {
            out += &format!(
                "<span role=img aria-label='Not secret' class='quiet warning'>{}Not secret</span>",
                self.icon("not-secret", SIGN)
            );
        }
        if narrow && x.focus != "filter" && view.filter.is_empty() && view.search.is_none() {
            out += &self.tool("to-filter", "search", "Search", "");
        } else {
            let searching = view.search.is_some() || !view.filter.is_empty();
            // Retain the space of the old trailing glyph and the separate clear button.
            let idle = if searching { "" } else { " idle" };
            let _ = write!(
                out,
                "<div class='find{idle}'>{}{}</div>",
                self.field("filter", "Search", "seek", ""),
                icon("search", SIGN, self.colours.quiet)
            );
            if searching {
                out += &self.tool("end-seek", "dismiss", "End the search", "");
            }
        }
        out + "</div>"
    }

    fn side(&self, width: f32) -> String {
        let foot = self.x.foot(self.common);
        let area = Area {
            x: 0.,
            y: TOOLS,
            w: width,
            h: foot - TOOLS,
        };
        let drag = self.x.mouse.drag.as_ref();
        let over = drag.and_then(|d| d.over.as_ref());
        let into = |path: &[u8], address: &str| {
            let here = matches!(over, Some(Target::Folder(link, folder))
                if link.at.address == address && folder == path);
            if here && drag.is_some_and(|d| d.act.is_some()) {
                " into"
            } else {
                ""
            }
        };
        let row = |press: String, place: &super::places::Place, line: bool| {
            let line = if line { " line" } else { "" };
            let view = self.x.view();
            let here =
                if place.address == view.link.at.address && place.path == view.current_folder() {
                    " here"
                } else {
                    ""
                };
            format!(
                "<button type=button id='{press}' class='f{}{line}{here}' {PRESS}='{press}' aria-label='{}'{}><span class=band></span>{}<span class=place>{}</span></button>",
                into(&place.path, &place.address),
                safe(&place.name),
                self.focus(&press),
                icon(place.icon, SIGN, self.colours.mark),
                safe(&place.name)
            )
        };
        let mut out = format!(
            "<div id=side class=s style='{}' role=navigation aria-label=Places>\
             <span class=h>Favourites</span>",
            at(area)
        );
        for (n, place) in self.common.favourites.iter().enumerate() {
            out += &row(format!("fav:{n}"), place, over == Some(&Target::Side(n)));
        }
        let end = over == Some(&Target::Side(self.common.favourites.len()));
        out += &format!(
            "<span class='h{}' {PRESS}='side-end'>Devices</span>",
            if end { " line" } else { "" }
        );
        for (n, place) in self.common.devices.iter().enumerate() {
            out += &row(format!("dev:{n}"), place, false);
        }
        if !self.common.searches.is_empty() {
            out += "<span class=h>Searches</span>";
        }
        let view = self.x.view();
        for (n, search) in self.common.searches.iter().enumerate() {
            let on = view.search.is_some()
                && view.filter.trim() == search.words
                && (view.link.at.address.as_str(), &view.path) == (&search.address, &search.path);
            let press = format!("sea:{n}");
            let words = safe(&plain(search.words.as_bytes()));
            let _ = write!(
                out,
                "<button type=button id='{press}' class='f{}' {PRESS}='{press}' aria-label='Search for {words}'{}><span class=band></span>{}<span class=place>{words}</span></button>",
                if on { " here" } else { "" },
                self.focus(&press),
                icon("search", SIGN, self.colours.mark),
            );
        }
        out + "</div>"
    }

    /// What is known of what is chosen, at the right: of one thing, of many together, or of the folder itself. It asks
    /// the place nothing: all of it was told with the list.
    fn info(&self, width: f32) -> String {
        let x = self.x;
        let view = x.view();
        let area = Area {
            x: x.size[0] - width,
            y: TOOLS,
            w: width,
            h: x.foot(self.common) - TOOLS,
        };
        let fact =
            |what: &str, words: String| format!("<p><span class=quiet>{what}:</span> {words}</p>");
        let one = view
            .at_cursor()
            .filter(|item| view.chosen.len() == 1 && view.chosen.contains(&item.path));
        let inside = if let Some(item) = one {
            format!(
                "{}<p><b>{}</b></p>{}",
                self.icon(sign(&item.entry, false), DETAILS_SIGN),
                name(&item.entry.name),
                self.known(item, None)
            )
        } else if view.chosen.is_empty() {
            let folder = view.current_folder();
            let mut facts = fact("Things", view.rows().len().to_string());
            if let Some(room) = view.room {
                facts += &fact("Free", size_words(room));
            }
            facts += &fact("Where", safe(&address(&view.link, folder)));
            format!(
                "{}<p><b>{}</b></p>{facts}",
                self.icon("folder", DETAILS_SIGN),
                safe(&title(view))
            )
        } else {
            let picked = view.picked();
            let sizes = picked.iter().filter_map(|item| item.entry.size);
            let bytes = sizes.fold(0u64, u64::saturating_add);
            let folders = picked.iter().filter(|item| item.folder()).count();
            let mut facts = fact("Folders among them", folders.to_string());
            facts += &fact("Files together", size_words(bytes));
            format!(
                "{}<p><b>{} things chosen</b></p>{facts}",
                self.icon("document", DETAILS_SIGN),
                picked.len()
            )
        };
        format!(
            "<div id=info class=s style='{}' role=group aria-label='What is known of it'>{inside}</div>",
            at(area)
        )
    }

    /// The columns of the list that have room: those of name, changed, size and kind, and those of the rights and the
    /// ending where somebody asked for them. The rights have a column only where the place tells some.
    fn widths(&self, half: usize, whole: f32) -> [f32; 6] {
        let [_, time, size, kind] = self.common.widths;
        let mut widths = [0., time, size, kind, 0., 0.];
        for (width, off) in widths.iter_mut().zip(self.common.off) {
            if off {
                *width = 0.;
            }
        }
        let [rights, ending] = self.common.more;
        let told = |row: &Row| row.item.entry.rights.is_some();
        if rights && self.x.halves[half].view.columns[0].iter().any(told) {
            widths[4] = RIGHTS;
        }
        if ending {
            widths[5] = ENDING;
        }
        for drop in [5, 4, 3, 1, 2] {
            if whole - widths.iter().sum::<f32>() >= MIN_NAME {
                break;
            }
            widths[drop] = 0.;
        }
        widths[0] = whole - widths.iter().sum::<f32>();
        widths
    }

    fn head(&self, half: usize, area: Area) -> String {
        let how = self.x.halves[half].view.how;
        let widths = self.widths(half, area.w - SCROLL);
        let mut out = format!(
            "<div class='a head' style='{}'>",
            at(Area { h: ROW, ..area })
        );
        let heads = [
            (By::Name, "name", "Name"),
            (By::Time, "time", "Date changed"),
            (By::Size, "size", "Size"),
            (By::Kind, "kind", "Kind"),
            (By::Rights, "rights", "Rights"),
            (By::Ending, "ending", "Ending"),
        ];
        for (n, (by, press, label)) in heads.into_iter().enumerate() {
            if widths[n] == 0. {
                continue;
            }
            let mut width = widths[n];
            if n > 0 {
                out += &format!("<span class=e {PRESS}='edge:{n}'><span></span></span>");
                width -= GRIP;
            }
            let (arrow, words) = match (how.by == by, how.down) {
                (true, false) => (self.arrow("up"), ", sorted"),
                (true, true) => (self.arrow("down"), ", sorted, the last first"),
                _ => (String::new(), ""),
            };
            let id = format!("by-{half}-{press}");
            let align = if by == By::Size { " class=m" } else { "" };
            out += &format!(
                "<button type=button id='{id}'{align} data-held=no {PRESS}='by-{press}' aria-label='{label}{words}' style='width:{width:.0}px'{}><span>{label}</span>{arrow}</button>",
                self.focus(&id)
            );
        }
        out + "</div>"
    }

    /// What a screen reader says of a row, and what is seen of it apart.
    fn label(&self, view: &View, row: &Row, at: usize, count: usize, chosen: bool) -> String {
        let entry = &row.item.entry;
        let mut words = vec![name(row.item.name()), safe(&sort_words(entry))];
        words.extend(Some(size_of(entry)).filter(|w| !w.is_empty()));
        words.extend(Some(self.when(entry)).filter(|w| !w.is_empty()));
        if row.item.folder() && view.how.look == Look::List {
            let open = view.open.contains(&row.item.path);
            words.push(if open { "open" } else { "closed" }.into());
        }
        if chosen {
            words.push("chosen".into());
        }
        words.push(format!("{} of {count}", at + 1));
        words.join(", ")
    }

    fn row(&self, half: usize, column: usize, at: usize, widths: &[f32; 6]) -> String {
        let view = &self.x.halves[half].view;
        let rows = &view.columns[column];
        let row = &rows[at];
        let entry = &row.item.entry;
        let chosen = column == view.active && view.chosen.contains(&row.item.path);
        let trail = column < view.active && view.trail.get(column) == Some(&row.item.path);
        let place = self.x.place_in(half, column, at, self.common);
        let over = self.x.mouse.drag.as_ref().is_some_and(|d| {
            d.act.is_some()
                && matches!(&d.over, Some(Target::Folder(link, path))
                    if link.same_place(&view.link) && *path == row.item.path)
        });
        let mut class = String::new();
        if matches!(view.how.look, Look::List) && at % 2 == 1 {
            class += " odd";
        }
        let focused = chosen && self.x.pane_focused(half);
        if focused {
            class += " c";
        } else if chosen || trail {
            class += " dim";
        }
        if over {
            class += " into";
        }
        let id = format!("r-{half}-{column}-{at}");
        let start = format!(
            "type=button id='{id}' tabindex=-1 {PRESS}='n:{half}:{column}:{at}' aria-label='{}'{}",
            self.label(view, row, at, rows.len(), chosen),
            self.focus(&id)
        );
        let drive = view.path.is_empty() && view.link.at.here() && view.search.is_none();
        let sign = sign(entry, drive);
        let on = if focused {
            self.colours.on_mark
        } else {
            self.colours.quiet
        };
        match view.how.look {
            look @ (Look::Icons | Look::Gallery) => {
                let big = match look {
                    Look::Icons => usize::from(view.how.big).min(2),
                    _ => 1,
                };
                let (font, height) = if big == 2 {
                    class += " big";
                    (LARGE_CAPTION, LARGE_HEIGHT)
                } else {
                    (CAPTION, CAPTION_HEIGHT)
                };
                let mut shown = format!(
                    "<span class=caption>{}</span>",
                    caption(row.item.name(), place.w, font)
                );
                // Reserve both lines, so a short name never moves the icon.
                let mut badge = place.h as u32 - 2 * GUTTER - GAP - height;
                if look == Look::Icons && self.common.icon_facts {
                    badge -= FACT as u32;
                    let _ = write!(shown, "<span class=fact>{}</span>", size_of(entry));
                }
                // The strip of the gallery without names: the room stays, so nothing moves.
                if look == Look::Gallery && self.common.bare_strip {
                    shown.clear();
                }
                format!(
                    "<button {start} class='i{class}' style='{}'>\
                     <span class=badge style='width:{badge}px;height:{badge}px'>{}</span>\
                     {shown}</button>",
                    super::page::at(place),
                    self.icon(sign, SIGNS[big])
                )
            }
            Look::Columns => format!(
                "<button {start} class='r column{class}' style='top:{:.0}px;width:{:.0}px'>\
                 <span class=band></span>{}<span class=n>{}</span>{}</button>",
                place.y,
                self.common.column - SCROLL - HAIR as f32,
                self.icon(sign, SIGN),
                name(row.item.name()),
                if row.item.folder() {
                    icon("right", ARROW, on)
                } else {
                    String::new()
                }
            ),
            Look::List => {
                let shown = name(row.item.name());
                let grouped = view.how.group != Group::None;
                let folds = row.item.folder() && view.search.is_none() && !drive && !grouped;
                let triangle = match folds {
                    true if view.open.contains(&row.item.path) => icon("down", ARROW, on),
                    true => icon("right", ARROW, on),
                    false => String::new(),
                };
                let press = if folds {
                    format!(" {PRESS}='t:{half}:{at}'")
                } else {
                    String::new()
                };
                let mut out = format!(
                    "<button {start} class='r{class}' style='top:{:.0}px;width:{:.0}px'><span class=band></span>\
                     <span class=n style='display:flex;align-items:center;flex:0 0 {:.0}px;padding-left:{:.0}px'>\
                     <span class=tri{press}>{triangle}</span>{}<span class=n>{shown}</span></span>",
                    place.y,
                    widths.iter().sum::<f32>(),
                    widths[0],
                    GAP as f32 + f32::from(row.deep) * INDENT,
                    self.icon(sign, SIGN),
                );
                let lasting = |n: usize| widths[n] > 0.;
                let words = [
                    String::new(),
                    self.when(entry),
                    size_of(entry),
                    safe(&sort_words(entry)),
                    match entry.rights.filter(|_| lasting(4)) {
                        Some(rights) => rights_words(rights),
                        None => String::new(),
                    },
                    match row.item.folder() || !lasting(5) {
                        true => String::new(),
                        false => name(super::names::ending(&entry.name).as_bytes()),
                    },
                ];
                for n in 1..6 {
                    if widths[n] > 0. {
                        let right = if n == 2 { " m" } else { "" };
                        let _ = write!(
                            out,
                            "<span class='d{right}' style='width:{:.0}px'>{}</span>",
                            widths[n], words[n]
                        );
                    }
                }
                out + "</button>"
            }
        }
    }

    /// The rows of one column in what scrolls them.
    fn rows(&self, half: usize, column: usize, body: Area, folder: &[u8]) -> String {
        let view = &self.x.halves[half].view;
        let count = view.columns[column].len();
        let id = self.x.part(half, column);
        let column_class = if view.how.look == Look::Columns {
            " columns"
        } else {
            ""
        };
        let mut out = format!(
            "<div id='{id}' class='s{column_class}' style='{}' {PRESS}='g:{half}:{column}'>",
            at(body)
        );
        let note = match view.state(folder) {
            Some(State::Failed(words)) => Some(safe(&super::names::told(words, 300))),
            Some(State::Loading) if count == 0 => Some("Looking …".into()),
            Some(State::Ready) if count == 0 => Some(
                match (
                    view.search.is_some() || !view.filter.is_empty(),
                    view.whole(),
                ) {
                    (true, _) => "No name has these words.",
                    (false, 0) => "Nothing is in this folder.",
                    (false, _) => "Only hidden files are in this folder. Ctrl+H shows them.",
                }
                .into(),
            ),
            _ => None,
        };
        if let Some(note) = note {
            let _ = write!(out, "<div class=note role=status>{note}</div>");
        }
        if count > 0 {
            let last = self.x.place_in(half, column, count - 1, self.common);
            let (w, h) = match view.how.look {
                Look::Gallery => (last.x + last.w, last.h),
                _ => (HAIR as f32, last.y + last.h),
            };
            // Bounds for the scroll bar: what is not in sight is not drawn.
            let _ = write!(
                out,
                "<div style='position:absolute;left:0;top:0;width:{w:.0}px;height:{h:.0}px'></div>"
            );
            let widths = self.widths(half, body.w - SCROLL);
            let drawn = self.x.drawn(half, column, self.common);
            // The headings of the groups that have a row in sight. The strip of the gallery has none.
            let heads = view.heads_of(column);
            for (group, (first, words)) in heads.iter().enumerate() {
                let next = heads.get(group + 1).map_or(count, |(first, _)| *first);
                if view.how.look == Look::Gallery || *first >= drawn.end || next <= drawn.start {
                    continue;
                }
                let place = self.x.head_place(half, column, group, self.common);
                let _ = write!(
                    out,
                    "<div class=gh style='top:{:.0}px;width:{:.0}px'>{words} <span>{}</span></div>",
                    place.y,
                    body.w - SCROLL,
                    next - first
                );
            }
            for row in drawn {
                out += &self.row(half, column, row, &widths);
            }
        }
        out + "</div>"
    }

    fn known(&self, item: &Item, count: Option<(usize, u64, bool)>) -> String {
        let entry = &item.entry;
        let link = &self.x.view().link;
        let mut facts = vec![("Kind", safe(&sort_words(entry)))];
        if let Some(size) = entry.size {
            facts.push(("Size", format!("{} ({size} bytes)", size_words(size))));
        }
        if let Some((things, bytes, whole)) = count {
            let more = if whole { "" } else { "more than " };
            facts.push((
                "In it",
                format!("{more}{things} things, {}", size_words(bytes)),
            ));
        } else if item.folder() && matches!(self.x.ask, Some(Ask::Facts(..))) {
            facts.push(("In it", "Counting …".into()));
        }
        if entry.time.is_some() {
            facts.push(("Changed", self.when(entry)));
        }
        if let Some(rights) = entry.rights {
            facts.push(("Rights", rights_words(rights)));
        }
        facts.push(("Where", safe(&address(link, &item.path))));
        let facts = facts
            .iter()
            .map(|(what, words)| format!("<p><span class=quiet>{what}:</span> {words}</p>"));
        facts.collect()
    }

    fn peek(&self, area: Area) -> String {
        let Some((item, peek)) = &self.x.peek else {
            return String::new();
        };
        let inside = match peek {
            Peek::Loading => "<div class=note role=status>Fetching …</div>".into(),
            Peek::Text(words) => format!("<pre>{}</pre>", text(words)),
            Peek::Picture(address) => format!(
                "<div style='text-align:center;padding:{PAD}px'><img alt='{}' src='{address}' style='max-width:{:.0}px;max-height:{:.0}px'></div>",
                name(&item.entry.name),
                area.w - (2 * PAD) as f32 - COLUMN_BAR,
                area.h - MESSAGE_PAD as f32
            ),
            Peek::No(words) => {
                let sign = sign(&item.entry, false);
                format!(
                    "<div style='text-align:center;padding:{DETAILS_PAD}px'>{}<h1 style='font-size:{DETAILS_TITLE}px;overflow-wrap:anywhere'>{}</h1><p>{}</p>{}</div>",
                    self.icon(sign, SIGNS[2]),
                    name(&item.entry.name),
                    safe(&super::names::told(words, 300)),
                    self.known(item, None)
                )
            }
        };
        format!(
            "<div id=look class=s style='{}' role=document aria-label='{}'>{inside}</div>",
            at(area),
            name(&item.entry.name)
        )
    }

    fn half(&self, half: usize) -> String {
        let x = self.x;
        let view = &x.halves[half].view;
        let area = x.area(half, self.common);
        let mut out = String::new();
        if x.halves.len() == 2 {
            let mark = if half == x.front {
                "font-weight:600"
            } else {
                ""
            };
            let line = Area {
                y: area.y - LINE,
                h: LINE,
                ..area
            };
            let _ = write!(
                out,
                "<div class='a foot' {PRESS}='g:{half}:0' style='{};{mark}'>{}</div>",
                at(line),
                safe(&title(view))
            );
        }
        match view.how.look {
            Look::List => {
                out += &self.head(half, area);
                out += &self.rows(half, 0, x.body(half, 0, self.common), &view.path);
            }
            Look::Icons => out += &self.rows(half, 0, area, &view.path),
            Look::Gallery => {
                let strip = x.body(half, 0, self.common);
                if half == x.front && !x.large {
                    out += &self.peek(Area {
                        h: area.h - strip.h,
                        ..area
                    });
                }
                out += &self.rows(half, 0, strip, &view.path);
            }
            Look::Columns => {
                let _ = write!(out, "<div id='h{half}' class=s style='{}'>", at(area));
                let folders = std::iter::once(&view.path).chain(&view.trail);
                let wide = self.common.column;
                for (column, folder) in folders.enumerate().take(view.columns.len()) {
                    let body = Area {
                        x: wide * column as f32,
                        y: 0.,
                        w: wide,
                        h: area.h - COLUMN_BAR,
                    };
                    out += &self.rows(half, column, body, folder);
                    let border = Area {
                        x: body.x + wide - GAP as f32,
                        w: RESIZE,
                        ..body
                    };
                    out += &Self::border(&format!("column-edge:{half}:{column}"), border);
                }
                // The last says what is known of a file.
                let one = view
                    .at_cursor()
                    .filter(|i| !i.folder() && view.chosen.len() == 1);
                let asked = !self.common.no_column_facts;
                if let Some(item) = one.filter(|_| half == x.front && asked) {
                    let body = Area {
                        x: wide * view.columns.len() as f32,
                        y: 0.,
                        w: wide + DETAILS_EXTRA,
                        h: area.h - COLUMN_BAR,
                    };
                    let _ = write!(
                        out,
                        "<div class=s style='{};padding:{DETAILS_PAD}px;overflow-wrap:anywhere'>{}<p><b>{}</b></p>{}</div>",
                        at(body),
                        self.icon(sign(&item.entry, false), DETAILS_SIGN),
                        name(&item.entry.name),
                        self.known(item, None)
                    );
                }
                out += "</div>";
            }
        }
        out
    }

    fn path_bar(&self, style: &str) -> String {
        let x = self.x;
        let view = x.view();
        let parts = steps(view);
        let folded = folded_steps(&parts, x.size[0]);
        // The page reader merges text and controls in document order. Give it the
        // group name as text too, before the first button.
        let mut out = format!(
            "<div id=way class='a way' style='{style}' role=group aria-labelledby=path-label>\
             <span class=a id=path-label style='width:{HAIR}px;height:{HAIR}px'>Path bar</span>"
        );
        for (n, (words, path)) in parts.iter().enumerate() {
            if folded.contains(&n) {
                if n == folded.start {
                    out += &self.arrow("right");
                    let count = folded.len();
                    let noun = if count == 1 { "folder" } else { "folders" };
                    let _ = write!(
                        out,
                        "<button type=button class='w folded' id='steps-menu' data-held=no {PRESS}='steps-menu' aria-label='Show {count} hidden {noun}' aria-haspopup=menu{}>…</button>",
                        self.focus("steps-menu")
                    );
                }
                continue;
            }
            if n > 0 {
                out += &self.arrow("right");
            }
            let into = x.mouse.drag.as_ref().is_some_and(|drag| {
                drag.act.is_some()
                    && matches!(&drag.over, Some(Target::Folder(link, folder))
                    if link.same_place(&view.link) && folder == path)
            });
            let into = if into { " into" } else { "" };
            let press = format!("step:{}:{n}", x.front);
            let label = safe(words);
            let part = format!(
                "id='{press}' data-held=no {PRESS}='{press}' aria-label='{label}' title='{label}'"
            );
            if n + 1 == parts.len() {
                let _ = write!(
                    out,
                    "<span class='w current{into}' {part} aria-current=location>{label}</span>"
                );
            } else {
                let _ = write!(
                    out,
                    "<button type=button class='w{into}' {part}{}>{label}</button>",
                    self.focus(&press)
                );
            }
        }
        out + "</div>"
    }

    fn foot(&self) -> String {
        let x = self.x;
        let view = x.view();
        let mut y = x.foot(self.common);
        let line = |y: f32, h: f32| {
            at(Area {
                x: 0.,
                y,
                w: x.size[0],
                h,
            })
        };
        let mut out = String::new();
        if !self.common.way_hidden {
            out += &self.path_bar(&line(y, LINE));
            y += LINE;
        }
        for task in self.common.tasks.iter().take(5) {
            out += &self.task(task, &line(y, TASK));
            y += TASK;
        }
        let count = view.rows().len();
        let chosen = view.chosen.len();
        let mut words = match (chosen, &view.search) {
            (0, Some(search)) if search.found.state == State::Loading => {
                format!("{count} found, looking on")
            }
            (0, Some(_)) => format!("{count} found"),
            (0, None) => match count {
                1 => "1 thing".into(),
                n => format!("{n} things"),
            },
            (n, _) => format!("{n} of {count} chosen"),
        };
        if view.state(&view.path) == Some(&State::Loading) && view.search.is_none() {
            words += ", looking";
        }
        if let Some(room) = view.room {
            words += &format!(", {} free", size_words(room));
        }
        if !view.link.at.here() {
            words += &format!("   {}", plain(view.link.at.address.as_bytes()));
        }
        let words = x.drag_words().or(x.message.clone()).unwrap_or(words);
        let _ = write!(
            out,
            "<div id=status class='a foot' role=status style='{}'>{}</div>",
            line(y, LINE),
            safe(&words)
        );
        out
    }

    fn task(&self, task: &Task, style: &str) -> String {
        let state = task.job.state();
        let id = task.id;
        let button = |what: &str, sign: &str, label: &str| {
            let press = format!("job:{id}:{what}");
            format!(
                "<button type=button class=t id='{press}' {PRESS}='{press}' aria-label='{label}'{}>{}</button>",
                self.focus(&press),
                self.icon(sign, SIGN)
            )
        };
        let part = state
            .total
            .filter(|total| *total > 0)
            .map(|total| (state.done as f64 / total as f64).min(1.));
        let mut words = match &state.end {
            None if state.held => "held".into(),
            None => match (state.total, part) {
                (Some(total), Some(part)) => {
                    let left = state.ran.as_secs_f64() * (1. - part) / part.max(0.001);
                    let left = match left {
                        _ if state.ran.as_secs() < 2 => String::new(),
                        left if left < 90. => format!(", {left:.0} s left"),
                        left => format!(", {:.0} min left", left / 60.),
                    };
                    format!("{} of {}{left}", size_words(state.done), size_words(total))
                }
                _ => size_words(state.done),
            },
            Some(End::Done) => "done".into(),
            Some(End::Stopped) => "stopped".into(),
            Some(End::Lost(why)) => super::names::told(why, 200),
        };
        if let Some(fault) = state.faults.last() {
            let more = state.faults.len() + state.more_faults - 1;
            words += &format!(". {fault}");
            if more > 0 {
                words += &format!(" (and {more} more)");
            }
        }
        let buttons = match &state.end {
            None => {
                let (sign, label) = match state.held {
                    true => ("play", "Go on"),
                    false => ("pause", "Hold"),
                };
                button("hold", sign, label) + &button("stop", "dismiss", "Stop")
            }
            Some(End::Done) => button("away", "dismiss", "Put away"),
            Some(_) => button("on", "play", "Go on") + &button("away", "dismiss", "Give up"),
        };
        format!(
            "<div class='a task' style='{style}'><span class=n role=status>{}  <span class=quiet>{}</span></span>\
             <span class=bar><b style='width:{:.0}px'></b></span>{buttons}</div>",
            safe(&task.title),
            safe(&words),
            part.unwrap_or(0.) * f64::from(PROGRESS)
        )
    }

    fn menu(&self) -> String {
        let Some(menu) = &self.x.menu else {
            return String::new();
        };
        let [w, h] = self.x.size;
        let tall = menu.items.len() as f32 * MENU_ROW + MENU_INSET;
        let area = Area {
            x: menu.at[0].min(w - 300.).max(0.),
            y: menu.at[1].min(h - tall).max(0.),
            w: 296_f32.min(w),
            h: tall.min(h),
        };
        let mut out = self.behind("close-menu");
        let _ = write!(
            out,
            "<div id=folder-menu class=menu role=menu style='{};overflow:auto'>",
            at(area)
        );
        for (n, (press, words, key)) in menu.items.iter().enumerate() {
            let class = if n == menu.on { " class=c" } else { "" };
            let id = format!("m-{n}");
            let _ = write!(
                out,
                "<button type=button id={id}{class} {PRESS}='{press}'{}><span class=n>{}</span><i>{key}</i></button>",
                self.focus(&id),
                safe(words)
            );
        }
        out + "</div>"
    }

    /// Takes what is pressed beside a menu or a question.
    fn behind(&self, press: &str) -> String {
        let area = Area {
            w: self.x.size[0],
            h: self.x.size[1],
            ..Area::default()
        };
        format!(
            "<div style='position:absolute;{}' {PRESS}='{press}'></div>",
            at(area)
        )
    }

    fn panel(&self, behind: &str, label: &str, inside: &str) -> String {
        let [w, h] = self.x.size;
        let wide = (w - 24.).min(460.);
        format!(
            "{}<div class=ask role=dialog aria-label='{label}' style='left:{:.0}px;top:{:.0}px;width:{wide:.0}px;max-height:{:.0}px;overflow:auto'>{inside}</div>",
            self.behind(behind),
            (w - wide) / 2.,
            (h * 0.16).min(100.),
            h * 0.8
        )
    }

    fn answers(&self, buttons: &[(&str, &str)]) -> String {
        let buttons = buttons.iter().map(|(press, words)| {
            format!(
                "<button type=button id='{press}' {PRESS}='{press}'{}>{words}</button>",
                self.focus(press)
            )
        });
        format!("<div class=go>{}</div>", buttons.collect::<String>())
    }

    fn ask(&self) -> String {
        let Some(ask) = &self.x.ask else {
            return String::new();
        };
        let wrong = self.x.wrong.as_ref().map_or(String::new(), |words| {
            format!("<p class=wrong role=alert>{}</p>", safe(words))
        });
        let inside = match ask {
            Ask::Name(item) => format!(
                "<h1>Rename {}</h1>{}{wrong}{}",
                name(&item.entry.name),
                self.field("name", "New name", "name-go", ""),
                self.answers(&[("name-go", "Rename"), ("no", "Cancel")])
            ),
            Ask::Way => format!(
                "<h1>Go to a folder</h1>{}{wrong}{}",
                self.field("path", "Its whole way", "path-go", ""),
                self.answers(&[("path-go", "Go"), ("no", "Cancel")])
            ),
            Ask::Ending(item, new) => {
                let end = |of: &[u8]| match super::names::ending(of) {
                    end if end.is_empty() => "none".to_owned(),
                    end => format!(".{}", name(end.as_bytes())),
                };
                format!(
                    "<h1>Another ending?</h1><p>The ending changes from {} to {}. Other programs may no longer know what the file is.</p>{}",
                    end(&item.entry.name),
                    end(new),
                    self.answers(&[("no", "Keep the name"), ("yes", "Change it")])
                )
            }
            Ask::Delete(items) => {
                let what = match items.as_slice() {
                    [one] => name(&one.entry.name),
                    many => format!("{} things", many.len()),
                };
                let some = items.iter().take(5).map(|item| name(&item.entry.name));
                let some = some.collect::<Vec<_>>().join(", ");
                let more = if items.len() > 5 { " …" } else { "" };
                format!(
                    "<h1>Delete {what} for good?</h1><p>{some}{more}</p><p>There is no recycle bin there. Folders go with all that is in them.</p>{}",
                    self.answers(&[("no", "Keep"), ("yes", "Delete for good")])
                )
            }
            Ask::Program(item) => {
                let program = sort(&item.entry) == Sort::Program;
                let words = if program {
                    "It is a program, or starts one. It can do everything that you can do on this computer."
                } else {
                    "The program that this computer has for such files opens it."
                };
                format!(
                    "<h1>{} {}?</h1><p>{}</p><p>{words}</p>{}",
                    if program { "Start" } else { "Open" },
                    name(&item.entry.name),
                    safe(&sort_words(&item.entry)),
                    self.answers(&[
                        ("no", "Cancel"),
                        ("yes", if program { "Start it" } else { "Open it" })
                    ])
                )
            }
            Ask::Fetch(item) => format!(
                "<h1>Download {}?</h1><p>{}, {}. It goes to the folder for downloads of this account and is not opened.</p>{}",
                name(&item.entry.name),
                safe(&sort_words(&item.entry)),
                size_of(&item.entry),
                self.answers(&[("no", "Cancel"), ("yes", "Download")])
            ),
            Ask::Facts(item, count) => format!(
                "<h1>{} {}</h1>{}{}",
                self.icon(sign(&item.entry, false), 32),
                name(&item.entry.name),
                self.known(item, *count),
                self.answers(&[("no", "Close")])
            ),
            Ask::Login => {
                let address = safe(&plain(self.x.view().link.at.address.as_bytes()));
                let going = match self.x.knocks {
                    true => "<p role=status>Connecting …</p>",
                    false => "",
                };
                format!(
                    "<h1>{address}</h1><p>FTP is not secret: everything, the password too, can be read on the way. \
                     The password is asked at each connection and never kept.</p>{}\
                     <div style='height:8px'></div>{}{wrong}{going}{}",
                    self.field("user", "Name", "to-password", ""),
                    self.field("password", "Password", "log-in", ""),
                    self.answers(&[("log-in", "Connect, not secret"), ("no", "Cancel")])
                )
            }
            Ask::Again => format!(
                "<h1>The connection has ended</h1><p>What was copied halfway can go on after a new one.</p>{}",
                self.answers(&[("yes", "Connect again"), ("no", "Close")])
            ),
            Ask::Names(items) => {
                let line = |id, label| {
                    format!(
                        "<div class=fl>{}</div>",
                        self.field(id, label, "names-go", "")
                    )
                };
                let windows = self.x.view().link.at.windows_names();
                // What the names would be now, before anything is done.
                let soon = match new_names(items, &self.x.fields, windows) {
                    Ok(pairs) => {
                        let last = |path: &[u8]| name(split(path).map_or(path, |(_, name)| name));
                        let some = pairs.iter().take(3).map(|(from, to)| {
                            format!(
                                "<p><span class=quiet>{}</span> → {}</p>",
                                last(from),
                                last(to)
                            )
                        });
                        let more = match pairs.len().saturating_sub(3) {
                            0 => String::new(),
                            more => format!("<p class=quiet>and {more} more</p>"),
                        };
                        some.collect::<String>() + &more
                    }
                    Err(_) if !wrong.is_empty() => String::new(),
                    Err(why) => format!("<p class=quiet>{}</p>", safe(&why)),
                };
                format!(
                    "<h1>New names for {} things</h1><p>The ending of a file stays. One undo gives all the old names back.</p>{}{}{}{}{}{soon}{wrong}{}",
                    items.len(),
                    line("find", "Replace this in each name"),
                    line("put", "with this"),
                    line("before", "Put this before each name"),
                    line("after", "Put this after each name"),
                    line("base", "Or one name for all, with a number"),
                    self.answers(&[("names-go", "Give the new names"), ("no", "Cancel")])
                )
            }
            Ask::Seek => {
                let line = |id, label| {
                    format!(
                        "<div class=fl>{}</div>",
                        self.field(id, label, "seek-go", "")
                    )
                };
                format!(
                    "<h1>Search by kind, size or date</h1><p>In this folder and in all below it. Leave empty what does not matter. \
                     The same can be typed into the search field, such as <b>kind:picture size&gt;1mb changed&lt;7d</b>.</p>{}{}{}{}{}{}{}{wrong}{}",
                    line("words", "A part of the name"),
                    line(
                        "kind",
                        "Kind: folder, file, picture, text, page, program or link"
                    ),
                    line("ending", "Ending, such as pdf"),
                    line("larger", "Larger than, such as 10mb"),
                    line("smaller", "Smaller than, such as 500kb"),
                    line("newer", "Changed in the last so many days"),
                    line("older", "Changed longer ago than so many days"),
                    self.answers(&[("seek-go", "Search"), ("no", "Cancel")])
                )
            }
        };
        self.panel("no", "Question", &inside)
    }

    /// Something of the name is there. Both stand beside each other, the first answer harms nothing.
    fn clash(&self, id: u64, asked: u64, clash: &Clash) -> String {
        let facts = |entry: &Entry| {
            let words = [safe(&sort_words(entry)), size_of(entry), self.when(entry)];
            let words = words.into_iter().filter(|w| !w.is_empty());
            words.collect::<Vec<_>>().join(", ")
        };
        let words = |answer: &Answer| match answer {
            Answer::Skip => ("skip", "Skip"),
            Answer::Both => ("both", "Keep both"),
            Answer::Replace => ("replace", "Replace"),
            Answer::Merge => ("merge", "Merge"),
            Answer::Stop => ("end", "Stop"),
        };
        let line = |all: bool| {
            let mut out = String::new();
            for answer in clash.answers() {
                let (what, words) = words(answer);
                if all && *answer == Answer::Stop {
                    continue;
                }
                let press = format!("job:{id}:{asked}:{what}{}", if all { "-all" } else { "" });
                let _ = write!(
                    out,
                    "<button type=button id='{press}' {PRESS}='{press}' aria-label='{words}{}'>{words}</button>",
                    if all { " for all" } else { "" }
                );
            }
            format!("<div class=go>{out}</div>")
        };
        let inside = format!(
            "<h1>{} is there already</h1><p><span class=quiet>There:</span> {}</p><p><span class=quiet>New:</span> {}</p>{}<p style='margin-top:14px' class=quiet>And for all that come after it:</p>{}",
            name(&clash.new.name),
            facts(&clash.there),
            facts(&clash.new),
            line(false),
            line(true)
        );
        self.panel("nothing", "Something of this name is there", &inside)
    }
}

#[cfg(test)]
fn page(x: &Explorer, common: &Common, now: i64) -> String {
    filled(&template(x, common, now), x)
}

/// The whole page, for [`filled`]. `now` is in seconds since 1970.
pub(crate) fn template(x: &Explorer, common: &Common, now: i64) -> String {
    let page = Page {
        x,
        common,
        now,
        colours: colours(x.light, x.contrast),
    };
    let c = &page.colours;
    let mut out = format!(
        "<!doctype html><html lang=en><meta charset=utf-8><title>{}</title><style>{}</style><body {INK}={} {QUIET}={}>",
        safe(&title(x.view())),
        style(c, x.contrast),
        c.ink,
        c.quiet
    );
    for half in 0..x.halves.len() {
        out += &page.half(half);
    }
    let side = x.side_width(common);
    if side > 0. {
        out += &page.side(side);
        let border = Area {
            x: side - RESIZE / 2.,
            y: TOOLS,
            w: RESIZE,
            h: x.foot(common) - TOOLS,
        };
        out += &Page::border("side-edge", border);
    }
    let info = x.info_width(common);
    if info > 0. {
        out += &page.info(info);
    }
    out += &page.tools();
    out += &page.foot();
    if x.large {
        let [w, h] = x.size;
        out += &page.behind("end-look");
        let area = Area {
            x: 16.,
            y: 48.,
            w: w - 32.,
            h: h - 64.,
        };
        let line = Area {
            y: 8.,
            h: 40.,
            ..area
        };
        let words = x.peek.as_ref().map(|(item, _)| name(&item.entry.name));
        let _ = write!(
            out,
            "<div class=task style='position:absolute;{}'><span class=n>{}</span>{}</div>{}",
            at(line),
            words.unwrap_or_default(),
            page.tool("end-look", "dismiss", "Close", ""),
            page.peek(area)
        );
    }
    let clash = common.asks().map(|t| {
        let state = t.job.state();
        (t.id, state.asked, state.clash.clone())
    });
    if let Some((id, asked, Some(clash))) = clash {
        out += &page.clash(id, asked, &clash);
    } else {
        out += &page.ask();
    }
    out += &page.menu();
    if let Some(frame) = x.mouse.frame {
        let _ = write!(out, "<div class=frame style='{}'></div>", at(frame));
    }
    out + "</body></html>"
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
