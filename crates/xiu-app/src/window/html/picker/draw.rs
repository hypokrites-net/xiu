//! The page of a new tab as HTML. Its sign, its icons and its pictures are shapes of our own.
use super::places::{Card, MOST};
use super::{Picker, ROWS};
use crate::page::own::{ENTER, INK, PRESS, QUIET};

/// For the text of an element and for the value of an attribute. What could reorder or hide text is left out.
pub(super) fn text(words: &str) -> String {
    escaped(&xiu_term::clean_title(words))
}

/// The same for what stands in a field: all of it, because it is what opens.
fn escaped(words: &str) -> String {
    let mut out = String::new();
    for c in words.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The colours of every page of Xiu's own.
pub(in crate::window) struct Colours {
    pub(in crate::window) ground: &'static str,
    pub(in crate::window) panel: &'static str,
    pub(in crate::window) edge: &'static str,
    pub(in crate::window) ink: &'static str,
    pub(in crate::window) quiet: &'static str,
    pub(in crate::window) mark: &'static str,
    pub(in crate::window) on_mark: &'static str,
}

/// Each text has 4.5 to 1 on its ground, and 7 to 1 under high contrast.
pub(in crate::window) fn colours(light: bool, contrast: bool) -> Colours {
    match (light, contrast) {
        (false, false) => Colours {
            ground: "#12161d",
            panel: "#1c212a",
            edge: "#5b6678",
            ink: "#e8ebf0",
            quiet: "#a9b2c0",
            mark: "#00769c",
            on_mark: "#ffffff",
        },
        (true, false) => Colours {
            ground: "#f4f5f7",
            panel: "#ffffff",
            edge: "#7a8494",
            ink: "#1b2028",
            quiet: "#4c5563",
            mark: "#00658a",
            on_mark: "#ffffff",
        },
        (false, true) => Colours {
            ground: "#000000",
            panel: "#000000",
            edge: "#ffffff",
            ink: "#ffffff",
            quiet: "#ffffff",
            mark: "#ffff00",
            on_mark: "#000000",
        },
        (true, true) => Colours {
            ground: "#ffffff",
            panel: "#ffffff",
            edge: "#000000",
            ink: "#000000",
            quiet: "#000000",
            mark: "#00007a",
            on_mark: "#ffffff",
        },
    }
}

/// The ground of the letters in a picture, and the letters.
pub(super) const PLATE: &str = "#10151d";
pub(super) const LETTERS: &str = "#ffffff";
/// The grounds of the pictures. A white sign on each has 4.5 to 1.
pub(super) const PICTURES: [&str; 8] = [
    "#1f6f8b", "#7a4fa3", "#a8483f", "#2f7a4d", "#3f5fae", "#94600f", "#9c3f78", "#4c6470",
];

/// The same name has the same colour everywhere.
fn picture_colour(name: &str) -> &'static str {
    let mix = |sum: u32, byte: u8| (sum ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    let sum = name.bytes().fold(0x811c_9dc5, mix);
    PICTURES[(sum ^ (sum >> 15)) as usize % PICTURES.len()]
}

/// One or two letters for a name.
pub(super) fn letters(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric());
    let first = words.filter_map(|word| word.chars().next());
    first.take(2).flat_map(char::to_uppercase).collect()
}

/// The sign of the window's icon, stroke by stroke.
const SIGN: &str = "<svg width=40 height=40 viewBox='-40 -40 336 336' aria-hidden=true>\
    <rect x='-40' y='-40' width='336' height='336' rx='81' fill='#171b23'/>\
    <g fill='none' stroke='#f4f5f8' stroke-linecap='round'>\
    <path stroke-width='17' d='M86 34Q74 84 30 128M205 54Q186 112 112 142'/>\
    <path stroke-width='19' d='M63 92V224'/><path stroke-width='17' d='M98 88V186'/>\
    <path stroke-width='16' d='M152 30Q144 66 110 98M140 62Q172 62 208 58M142 76Q168 112 228 136'/>\
    <path stroke-width='14' d='M182 122Q160 142 124 154M200 146Q168 176 122 190'/></g>\
    <path fill='none' stroke='#59b8ff' stroke-width='17' stroke-linecap='round' d='M222 168Q180 214 114 230'/></svg>";

fn icon(shapes: &str, size: u32, colour: &str) -> String {
    format!(
        "<svg width={size} height={size} viewBox='0 0 24 24' fill='none' stroke='{colour}' stroke-width='1.8' \
         stroke-linecap='round' stroke-linejoin='round' aria-hidden=true>{shapes}</svg>"
    )
}

/// The shape on which the letters of a card stand, in a box of 150 by 84.
fn plate(card: &Card, contrast: bool) -> String {
    let edge = if contrast { "#ffffff" } else { "none" };
    let shapes = match (card.kind, card.drive) {
        ("files", true) => {
            let bar = card.full.map_or(String::new(), |full| {
                let long = 106. * f32::from(full.min(100)) / 100.;
                // Nearly full is seen without reading.
                let colour = if full >= 90 { "#ff8a70" } else { "#59b8ff" };
                format!(
                    "<rect x='22' y='62' width='106' height='8' rx='4' fill='#4a5566'/>\
                     <rect x='22' y='62' width='{long:.1}' height='8' rx='4' fill='{colour}'/>"
                )
            });
            format!(
                "<rect x='8' y='4' width='134' height='76' rx='12' fill='{PLATE}' stroke='{edge}'/>{bar}"
            )
        }
        ("files" | "sftp" | "sshfs" | "ftp" | "smb", _) => format!(
            "<path d='M12 14a8 8 0 0 1 8-8h32l12 12h66a8 8 0 0 1 8 8v46a8 8 0 0 1-8 8H20a8 8 0 0 1-8-8z' \
             fill='{PLATE}' stroke='{edge}'/>"
        ),
        ("site", _) => format!(
            "<circle cx='75' cy='42' r='40' fill='{PLATE}' stroke='{edge}'/>\
             <path d='M38 26h74M38 58h74' stroke='#4a5566' fill='none'/>"
        ),
        ("file", _) => format!(
            "<path d='M42 2h48l18 18v62H42z' fill='{PLATE}' stroke='{edge}'/>\
             <path d='M90 2v18h18M52 66h46M52 73h30' stroke='#8b98ab' fill='none'/>"
        ),
        _ => format!(
            "<rect x='4' y='2' width='142' height='80' rx='9' fill='{PLATE}' stroke='{edge}'/>\
             <circle cx='15' cy='12' r='3' fill='#8b98ab'/><circle cx='25' cy='12' r='3' fill='#8b98ab'/>\
             <path d='M18 36l9 9-9 9M32 56h14' fill='none' stroke='#59b8ff' stroke-width='4' stroke-linecap='round' \
             stroke-linejoin='round'/>"
        ),
    };
    format!("<svg width=150 height=84 viewBox='0 0 150 84' aria-hidden=true>{shapes}</svg>")
}

/// A break takes a whole flex line but no height. Only the breaks for the current
/// width are shown, so a resize needs neither a new page nor a second set of buttons.
fn tile_rows(count: usize) -> String {
    let mut css = String::new();
    // The widths, side padding and gap below. At most eight fit in main.
    for (tile, padding, limit, screen) in [(104, 24, 8, ""), (92, 16, 5, " and (max-width:560px)")]
    {
        for fit in 2..=limit.min(count) {
            let width = 2 * padding + fit * tile + (fit - 1) * 8;
            css += &format!("@media(min-width:{width}px){screen}{{.break{{display:none}}");
            let rows = count.div_ceil(fit);
            for row in 1..rows {
                // Share the remainder among the first rows, one extra tile each.
                let after = row * (count / rows) + row.min(count % rows);
                css += &format!(".after{after}{{display:block}}");
            }
            css.push('}');
        }
    }
    css
}

fn style(light: bool, contrast: bool, count: usize) -> String {
    let Colours {
        ground,
        panel,
        edge,
        ink,
        quiet,
        mark,
        on_mark,
    } = colours(light, contrast);
    let shade = if contrast { edge } else { panel };
    let scrim = if light {
        "rgba(20,26,36,.45)"
    } else {
        "rgba(0,0,0,.6)"
    };
    format!(
        "*{{box-sizing:border-box}}\
        body{{position:relative;min-height:100vh;margin:0;background:{ground};color:{ink};font:15px/22px 'Segoe UI','Noto Sans',sans-serif}}\
        header{{display:flex;align-items:center;gap:12px;padding:20px 24px 0}}\
        h1{{font-size:24px;line-height:32px;margin:0;font-weight:600}}\
        main{{max-width:968px;margin:0 auto;padding:28px 24px 40px}}\
        h2{{font-size:18px;line-height:26px;margin:36px 0 12px;font-weight:600}}\
        p{{margin:8px 0 0;color:{quiet}}}\
        input{{height:40px;padding:0 12px;border:1px solid {edge};border-radius:10px;background:{panel};color:{ink};\
        font:inherit;min-width:0;width:100%}}\
        button{{min-height:40px;padding:6px 16px;border:1px solid {edge};border-radius:10px;background:{panel};\
        color:{ink};font:inherit;text-align:left;cursor:pointer}}\
        input:focus,button:focus{{outline:3px solid {mark};outline-offset:2px}}\
        button:hover,.go{{background:{mark};color:{on_mark}}}\
        button:hover span{{color:{on_mark}}}\
        [hidden],#rows[hidden],.row[hidden]{{display:none}}\
        .field{{position:relative;max-width:680px;margin:0 auto}}\
        #line{{height:60px;border-radius:30px;padding:0 104px 0 26px;font-size:18px}}\
        #open{{position:absolute;right:9px;top:9px;height:42px;border-radius:21px;padding:0 20px}}\
        #rows{{position:absolute;left:14px;right:14px;top:66px;z-index:3;border:1px solid {edge};border-radius:14px;\
        background:{panel};padding:6px;box-shadow:0 8px 24px rgba(0,0,0,.35)}}\
        .row{{display:block;width:100%;border:0;border-radius:9px;overflow-wrap:anywhere}}\
        .chosen{{background:{mark};color:{on_mark}}}\
        .tiles{{display:flex;flex-wrap:wrap;justify-content:center;align-items:flex-start;gap:0 8px;margin:20px 0 0}}\
        .break{{display:none;width:100%;height:0}}{}\
        .tile{{flex:none;width:104px;margin-top:10px;padding:8px 2px;border-color:transparent;background:transparent;border-radius:16px;\
        text-align:center;font-size:13px;line-height:18px}}\
        .tile i{{display:block;width:64px;height:64px;margin:0 auto 8px;padding:17px;border:1px solid {edge};\
        border-radius:18px;background:{panel}}}\
        .tile svg{{display:block}}\
        .grid{{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:18px}}\
        .card{{position:relative;min-width:0}}\
        .place{{display:block;width:100%;padding:0 0 15px;border:1px solid {shade};border-radius:16px;\
        overflow:hidden}}\
        .pic{{display:block;position:relative;height:126px}}\
        .pic>svg{{position:absolute;left:50%;top:21px;margin-left:-75px}}\
        .pic .sort{{position:absolute;left:12px;top:12px;width:20px;height:20px}}\
        .pic .sort svg{{display:block}}\
        .pic b,button:hover .pic b{{position:absolute;left:50%;top:40px;margin-left:-60px;width:120px;\
        text-align:center;font-size:30px;line-height:40px;font-weight:600;color:{LETTERS}}}\
        .pic .behind,button:hover .pic .behind{{margin-left:-22px;width:92px}}\
        .pic .digit,button:hover .pic .digit{{position:absolute;right:10px;bottom:10px;min-width:22px;\
        border-radius:6px;background:{PLATE};color:{LETTERS};text-align:center;font-size:13px;line-height:22px}}\
        .name,.at{{display:block;margin:0 14px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}}\
        .name{{margin-top:10px;font-weight:600}}\
        .at{{color:{quiet};font-size:13px;line-height:18px;margin-top:3px}}\
        .more{{position:absolute;right:10px;top:10px;width:34px;min-height:28px;height:28px;padding:0;\
        text-align:center;border-radius:9px;line-height:20px}}\
        .under{{display:flex;flex-wrap:wrap;gap:8px;margin-top:18px}}\
        .small{{font-size:13px;line-height:18px;margin-top:30px}}\
        .small button{{font-size:13px;line-height:18px}}\
        #scrim{{position:absolute;left:0;top:0;right:0;bottom:0;z-index:5;background:{scrim}}}\
        #over{{position:absolute;left:0;right:0;z-index:6;padding:0 12px 24px}}\
        .pop{{max-width:560px;margin:0 auto;padding:18px 20px 20px;border:1px solid {edge};border-radius:18px;\
        background:{ground};box-shadow:0 12px 40px rgba(0,0,0,.5)}}\
        .pop h2{{margin:0 0 12px}}\
        .line{{display:flex;gap:6px;margin:0 0 6px}}\
        .line .to{{flex:1 1 0;min-width:0}}\
        .line .to span{{display:block;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}}\
        .line .to .at{{margin:0}}\
        .parts{{display:flex;flex-wrap:wrap;gap:10px;margin-top:14px}}\
        label{{display:block;flex:1 1 150px;min-width:0;font-size:13px;line-height:20px;color:{quiet}}}\
        label.narrow{{flex:0 1 90px}}\
        label.wide{{margin-top:10px}}\
        label input{{display:block;font-size:15px}}\
        @media(max-width:860px){{.grid{{grid-template-columns:repeat(2,minmax(0,1fr))}}}}\
        @media(max-width:560px){{.grid{{grid-template-columns:minmax(0,1fr)}}header{{padding:14px 16px 0}}\
        main{{padding:20px 16px 28px}}.tile{{width:92px}}}}",
        tile_rows(count)
    )
}

struct Page<'a> {
    focus: &'a str,
    /// The pop-up is over it, so nothing in it can be used.
    under: bool,
}

impl Page<'_> {
    fn focus(&self, id: &str) -> &'static str {
        if self.focus == id { " autofocus" } else { "" }
    }

    /// `at` is whether `Tab` stops there: once in each group.
    fn button(
        &self,
        id: &str,
        press: &str,
        class: &str,
        at: bool,
        name: &str,
        inside: &str,
    ) -> String {
        let label = match name {
            "" => String::new(),
            name => format!(" aria-label='{}'", text(name)),
        };
        format!(
            "<button type=button id={id} class='{class}' {PRESS}='{press}'{label}{}{}{}>{inside}</button>",
            if at { "" } else { " tabindex=-1" },
            if self.under { " disabled" } else { "" },
            self.focus(id)
        )
    }

    fn input(
        &self,
        id: &str,
        name: &str,
        hint: &str,
        value: &str,
        enter: &str,
        more: &str,
    ) -> String {
        format!(
            "<input id={id} aria-label='{}' placeholder='{}' value='{}' {ENTER}={enter} {more}{}{}>",
            text(name),
            text(hint),
            escaped(value),
            if self.under { " disabled" } else { "" },
            self.focus(id)
        )
    }

    fn card(&self, at: usize, card: &Card, stop: bool, contrast: bool, icon_of: &str) -> String {
        let ground = if contrast {
            "#000000"
        } else {
            picture_colour(&card.name)
        };
        // Beside the prompt of a terminal, else in the middle.
        let terminal = matches!(card.kind, "shell" | "ssh" | "telnet" | "linux");
        let digit = card.digit.map_or(String::new(), |digit| {
            format!("<span class=digit>{digit}</span>")
        });
        let inside = format!(
            "<span class=pic style='background:{ground}'>{}<span class=sort>{}</span><b class='{}'>{}</b>{digit}</span>\
             <span class=name>{}</span><span class=at>{}</span>",
            plate(card, contrast),
            icon(icon_of, 20, "#ffffff"),
            if terminal { "behind" } else { "" },
            text(&letters(&card.name)),
            text(&card.name),
            text(&card.detail)
        );
        let name = format!("{}, {}", card.name, card.detail);
        let press = format!("card:{at}");
        let open = self.button(&format!("card{at}"), &press, "place", stop, &name, &inside);
        let more = self.button(
            &format!("more{at}"),
            &format!("more:{at}"),
            "more",
            false,
            &format!("More about {}", card.name),
            "\u{22ef}",
        );
        format!("<div class=card>{open}{more}</div>")
    }
}

/// The page. All that comes from outside this program goes through [`text`].
pub(super) fn page(picker: &Picker, focus: &str) -> String {
    let (model, mine) = (&picker.model, &picker.model.mine);
    let Colours { ink, quiet, .. } = colours(mine.light, mine.contrast);
    let of = Page {
        focus,
        under: picker.pop.is_some(),
    };
    let away = if of.under { " aria-hidden=true" } else { "" };
    let kinds: Vec<_> = picker.kinds().collect();
    let mut out = format!(
        "<!doctype html><html lang=en><meta charset=utf-8><title>New tab</title><style>{}</style>\
         <body {INK}={ink} {QUIET}={quiet}><header{away}>{SIGN}<h1>Xiu</h1></header><main{away}><div class=field>",
        style(mine.light, mine.contrast, kinds.len())
    );
    let hint = format!("Address or name. Enter opens {}", model.default);
    out += &of.input("line", "Address or name", &hint, &picker.text, "line", "");
    out += &of.button("open", "line", "go", true, "", "Open");
    let hidden = |hidden: bool| if hidden { " hidden" } else { "" };
    let rows: &[String] = if of.under { &[] } else { &picker.rows };
    out += &format!("<div id=rows{}>", hidden(rows.is_empty()));
    for at in 0..ROWS {
        let row = rows.get(at);
        let class = if picker.chosen == Some(at) {
            "row chosen"
        } else {
            "row"
        };
        out += &format!(
            "<button type=button id=row{at} class='{class}' tabindex=-1 {PRESS}=row:{at}{}>{}</button>",
            hidden(row.is_none()),
            row.map_or(" ".into(), |row| text(row))
        );
    }
    out += "</div></div><div class=tiles role=group aria-label='Kinds of session'>";
    let stop = kinds
        .iter()
        .position(|kind| kind.id == picker.tile)
        .unwrap_or(0);
    for (at, kind) in kinds.iter().enumerate() {
        if at > 0 {
            out += &format!("<span class='break after{at}' aria-hidden=true></span>");
        }
        let inside = format!("<i>{}</i>{}", icon(kind.icon, 28, ink), text(kind.name));
        let (id, press) = (format!("tile-{}", kind.id), format!("tile:{}", kind.id));
        out += &of.button(&id, &press, "tile", at == stop, "", &inside);
    }
    out += "</div><h2>Sessions</h2><div class=grid>";
    let all: Vec<usize> = model.shown().collect();
    let most = if picker.all { all.len() } else { MOST };
    let shown = &all[..all.len().min(most)];
    let stop = shown.iter().position(|at| *at == picker.card).unwrap_or(0);
    for (place, at) in shown.iter().enumerate() {
        let card = &model.cards[*at];
        let icon_of = picker.kind(card.kind).map_or("", |kind| kind.icon);
        out += &of.card(*at, card, place == stop, mine.contrast, icon_of);
    }
    out += "</div><div class=under>";
    if all.len() > MOST {
        let name = if picker.all {
            "Show fewer".into()
        } else {
            format!("Show all ({})", all.len())
        };
        out += &of.button("all", "all", "", true, "", &name);
    }
    if model.recents {
        out += &of.button(
            "clear",
            "clear",
            "",
            true,
            "",
            "Clear the list of last sessions",
        );
    }
    let off = model.cards.len() - all.len();
    if off > 0 {
        let name = format!("Show what was taken off this page ({off})");
        out += &of.button("back", "back", "", true, "", &name);
    }
    out += "</div><div class=small>";
    let (switch, told) = if mine.skipped {
        (
            "Show this page in new tabs again",
            "New tabs open the default profile. The settings have the same choice under New tabs.",
        )
    } else {
        (
            "Always open the default profile",
            "New tabs then skip this page. To undo it, open the settings and choose New tabs.",
        )
    };
    out += &of.button("always", "always", "", true, "", switch);
    out += &format!("<p>{told}</p>");
    out += "<p>\u{3bb} or Ctrl+Shift+` shows the shell. Esc goes back to where you were.</p></div></main>";
    out += &over(picker, focus);
    out += "</html>";
    out
}

/// So many places stand in the pop-up before somebody asks for all.
pub(super) const PLACES: usize = 6;

/// The pop-up of a kind.
fn over(picker: &Picker, focus: &str) -> String {
    let Some(pop) = &picker.pop else {
        return String::new();
    };
    let kind = &picker.kinds[pop.kind];
    let of = Page {
        focus,
        under: false,
    };
    let title = text(kind.title);
    let mut out = format!(
        "<div id=scrim {PRESS}=close></div><div id=over {PRESS}=close style='top:{:.0}px'>\
         <div class=pop {PRESS}=none role=dialog aria-label='{title}'><h2>{title}</h2>",
        pop.top + 24.
    );
    let places = picker.model.of_kind(kind);
    let most = if pop.all { places.len() } else { PLACES };
    let stop = places.iter().position(|at| *at == pop.place).unwrap_or(0);
    for (place, at) in places.iter().take(most).enumerate() {
        let card = &picker.model.cards[*at];
        // A place of another kind says what it opens here.
        let lent = card.whole_for(kind.id).filter(|_| card.kind != kind.id);
        let detail = lent.as_deref().unwrap_or(&card.detail);
        let inside = format!(
            "<span>{}</span><span class=at>{}</span>",
            text(&card.name),
            text(detail)
        );
        let name = format!("{}, {detail}", card.name);
        out += "<div class=line>";
        out += &of.button(
            &format!("place{at}"),
            &format!("place:{at}"),
            "to",
            place == stop,
            &name,
            &inside,
        );
        if card.whole.is_some() && kind.whole.is_some() {
            out += &of.button(
                &format!("edit{at}"),
                &format!("edit:{at}"),
                "",
                false,
                &format!("Change {} before it opens", card.name),
                "Change",
            );
        }
        out += "</div>";
    }
    if places.len() > most {
        let name = format!("Show all ({})", places.len());
        out += &of.button("allplaces", "allplaces", "", true, "", &name);
    }
    if !kind.parts.is_empty() {
        out += "<div class=parts>";
        for (at, part) in kind.parts.iter().enumerate() {
            let class = if part.narrow { "narrow" } else { "" };
            let value = pop.fields.parts.get(at).map_or("", String::as_str);
            let input = of.input(&format!("part{at}"), part.name, part.hint, value, "go", "");
            out += &format!("<label class='{class}'>{}{input}</label>", text(part.name));
        }
        out += "</div>";
    }
    if let Some(name) = kind.whole {
        let input = of.input("whole", name, "", &pop.fields.whole, "go", "");
        out += &format!("<label class=wide>{}{input}</label>", text(name));
    }
    if kind.password.is_some() {
        // The field has dots alone. What they stand for is never on the page.
        let dots = "\u{2022}".repeat(pop.secret.letters());
        let input = of.input("secret", "Password", "", &dots, "go", "type=password");
        out += &format!("<label class=wide>Password{input}</label>");
    }
    out += &format!("<p>{}</p><div class=under>", text(kind.says));
    if kind.whole.is_some() {
        out += &of.button("go", "go", "go", true, "", &text(kind.go));
    }
    out += &of.button("cancel", "close", "", true, "", "Cancel");
    out += "</div></div></div>";
    out
}
