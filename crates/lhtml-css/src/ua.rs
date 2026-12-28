// Third-party text: UA_STYLESHEET and QUIRKS_STYLESHEET below are copied, in part and adapted, from the WHATWG HTML
// Standard's Rendering section (15.3, 15.4). Copyright © WHATWG (Apple, Google, Mozilla, Microsoft); these portions
// are under the BSD 3-Clause License, whose notice is in this crate's LICENSE-WHATWG.

//! The user agent style sheet: the HTML standard's Rendering section (15), as far as the
//! registry's properties reach.
//!
//! The standard writes it with logical properties (`margin-block`, `padding-inline-start`), and
//! so do the rules here. Rules for properties the registry does not have yet
//! (lists' markers, form controls, ruby) are added with those properties.

use std::sync::OnceLock;

use lhtml_dom::{Document, NodeId, QuirksMode};

use crate::stylesheet::{DeclarationBlock, Origin, StyleSheet, parse_style_attribute};

/// A select is a drop-down when it is single-select and has a display size of one.
pub fn is_select_dropdown(doc: &Document, node: NodeId) -> bool {
    if !doc.is_html_element(node, "select") || doc.attr(node, "multiple").is_some() {
        return false;
    }
    // Only the distinction between one and many rows matters.
    let size = doc.attr(node, "size").unwrap_or("").trim_ascii_start();
    let digits = size.strip_prefix('+').unwrap_or(size).trim_start_matches('0');
    let mut digits = digits.bytes().take_while(u8::is_ascii_digit);
    !digits
        .next()
        .is_some_and(|digit| digit > b'1' || digits.next().is_some())
}

/// The outer box of a base list leaves its display and row layout customizable.
pub(crate) fn base_list_style() -> &'static DeclarationBlock {
    static STYLE: OnceLock<DeclarationBlock> = OnceLock::new();
    STYLE.get_or_init(|| {
        parse_style_attribute(
            "box-sizing: content-box; white-space: normal; color: inherit; background-color: transparent;
             border: 1px solid currentColor; overflow: auto; text-indent: inherit",
            QuirksMode::NoQuirks,
        )
    })
}

/// HTML §15.5: these UA declarations apply to drop-downs with base appearance.
/// The cascade resolves the logical minimums against the writing mode and line height.
pub(crate) fn base_select_style() -> &'static DeclarationBlock {
    static STYLE: OnceLock<DeclarationBlock> = OnceLock::new();
    STYLE.get_or_init(|| {
        parse_style_attribute(
            "color: inherit; line-height: inherit; white-space: normal; text-indent: inherit;
             background-color: transparent; border-color: currentColor; border-radius: 0.5em;
             padding-block: 0.25em; padding-inline: 0.5em; min-width: 24px; min-height: 24px;
             display: inline-flex; gap: 0.5em",
            QuirksMode::NoQuirks,
        )
    })
}

/// The HTML standard's UA style sheet (15.3 and 15.4), the subset the registry can say.
pub const UA_STYLESHEET: &str = r#"
@namespace url(http://www.w3.org/1999/xhtml);
@namespace svg url(http://www.w3.org/2000/svg);
svg|style, svg|script, svg|title, svg|desc, svg|metadata { display: none; }

address, blockquote, center, dialog, div, figure, figcaption, footer, form,
header, hr, legend, listing, main, p, plaintext, pre, search, xmp, article,
aside, :heading, hgroup, nav, section, table, caption,
colgroup, col, thead, tbody, tfoot, tr, td, th, dir, dd, dl, dt, menu,
ol, ul, li, bdi, output, [dir=rtl i], [dir=ltr i], [dir=auto i] { unicode-bidi: isolate; }
bdo, bdo[dir] { unicode-bidi: isolate-override; }
[dir=rtl i] { direction: rtl; }
[dir=ltr i], [dir=auto i]:dir(ltr), bdi:dir(ltr) { direction: ltr; }
[dir=auto i]:dir(rtl), bdi:dir(rtl) { direction: rtl; }
input[dir=auto i]:is([type=search i], [type=tel i], [type=url i], [type=email i]),
textarea[dir=auto i], pre[dir=auto i] { unicode-bidi: plaintext; }

/* 15.3.1 Hidden elements */
slot { display: contents; }
area, base, basefont, datalist, head, link, meta, noembed,
noframes, param, rp, script, style, template, title {
  display: none;
}
[hidden]:not([hidden=until-found i]):not(embed) { display: none; }
[hidden=until-found i]:not(embed) { content-visibility: hidden; }
embed[hidden] { display: inline; height: 0; width: 0; }
input[type=hidden i] { display: none !important; }

/* 15.3.2 The page */
html, body { display: block; }

/* 15.3.3 Flow content */
address, blockquote, center, dialog, div, figure, figcaption, footer, form,
header, hr, legend, listing, main, p, plaintext, pre, search, xmp {
  display: block;
}
blockquote, figure, listing, p, plaintext, pre, xmp {
  margin-block: 1em;
}
blockquote, figure { margin-inline: 40px; }
address { font-style: italic; }
listing, plaintext, pre, xmp {
  font-family: monospace; white-space: pre;
}
dialog:not([open]) { display: none; }
dialog {
  border-style: solid; border-width: 1px; padding: 1em;
  background-color: white; color: black;
}
[popover]:not(:popover-open):not(dialog[open]) { display: none; }
[popover] {
  position: fixed; inset: 0; width: fit-content; height: fit-content; margin: auto;
  border: solid; padding: 0.25em; overflow: auto; color: black; background-color: white;
}
center { text-align: center; }
marquee { display: inline-block; overflow: hidden; }

/* 15.4.1 Embedded content: replaced elements clip their content at the content box */
img, video, canvas, iframe, embed, object {
  overflow: clip; overflow-clip-margin: content-box;
}
/* SVG 2 §5.2 user agent style: an svg element in the document clips at its viewport */
svg|svg:not(:root) { overflow: hidden; overflow-clip-margin: content-box; }
/* css-transforms-1 §5: elements inside an SVG transform about its origin, not their center */
svg|*:not(svg|svg), svg|*:not(svg|foreignObject) > svg|svg { transform-origin: 0 0; }

/* 15.3.4 Phrasing content */
cite, dfn, em, i, var { font-style: italic; }
b, strong { font-weight: bolder; }
u, ins { text-decoration: underline; }
rt { display: ruby-text; }
s, strike, del { text-decoration: line-through; }
code, kbd, samp, tt { font-family: monospace; }
code, kbd, samp, tt, listing, plaintext, pre, xmp { text-autospace: no-autospace; }
big { font-size: larger; }
small { font-size: smaller; }
sub { vertical-align: sub; }
sup { vertical-align: super; }
sub, sup { line-height: normal; font-size: smaller; }
:link { color: #0000EE; }
:visited { color: #551A8B; }
/* css-overflow-5 §3.2: a scroll marker acts as a link to its element */
*::scroll-marker, *::column::scroll-marker { color: #0000EE; }
/* §3.1: the group always contains its markers' layout */
*::scroll-marker-group { contain: layout !important; }
mark { background-color: yellow; color: black; }
nobr { white-space: nowrap; }
wbr { display: inline; }

/* 15.3.6 Sections and headings */
article, aside, :heading, hgroup, nav, section {
  display: block;
}
:heading { font-weight: bold; }
:heading(1) { margin-block: 0.67em; font-size: 2.00em; }
:heading(2) { margin-block: 0.83em; font-size: 1.50em; }
:heading(3) { margin-block: 1.00em; font-size: 1.17em; }
:heading(4) { margin-block: 1.33em; font-size: 1.00em; }
:heading(5) { margin-block: 1.67em; font-size: 0.83em; }
:heading(6, 7, 8, 9) { margin-block: 2.33em; font-size: 0.67em; }

/* 15.3.7 Lists */
dir, dd, dl, dt, menu, ol, ul { display: block; }
li { display: list-item; text-align: match-parent; }
ol, ul, menu, dir { list-style-type: disc; }
ol { list-style-type: decimal; }
dir, dl, menu, ol, ul { margin-block: 1em; }
:is(dir, dl, menu, ol, ul) :is(dir, dl, menu, ol, ul) { margin-block: 0; }
dd { margin-inline-start: 40px; }
dir, menu, ol, ul { padding-inline-start: 40px; }

/* 15.3.8 Tables */
table { display: table; }
caption { display: table-caption; }
colgroup, colgroup[hidden] { display: table-column-group; }
col, col[hidden] { display: table-column; }
thead, thead[hidden] { display: table-header-group; }
tbody, tbody[hidden] { display: table-row-group; }
tfoot, tfoot[hidden] { display: table-footer-group; }
tr, tr[hidden] { display: table-row; }
td, th { display: table-cell; }
table { box-sizing: border-box; border-spacing: 2px; border-collapse: separate; text-indent: initial; }
td, th { padding: 1px; }
th { font-weight: bold; }
caption { text-align: center; }
thead, tbody, tfoot, table > tr { vertical-align: middle; }
tr, td, th { vertical-align: inherit; }
td[nowrap], th[nowrap] { white-space: nowrap; }

/* Keep rules within their own table, including when tables are nested. */
table:is([rules=none i], [rules=groups i], [rules=rows i], [rules=cols i], [rules=all i]) {
  border-collapse: collapse;
  border-style: hidden;
}
table[rules=groups i] > :is(thead, tbody, tfoot),
table[rules=rows i] > tr,
table[rules=rows i] > :is(thead, tbody, tfoot) > tr {
  border-block-start: 1px solid black; border-block-end: 1px solid black;
}
table[rules=groups i] > colgroup,
table[rules=cols i] > tr > :is(td, th),
table[rules=cols i] > :is(thead, tbody, tfoot) > tr > :is(td, th) {
  border-inline-start: 1px solid black; border-inline-end: 1px solid black;
}
table[rules=all i] > tr > :is(td, th),
table[rules=all i] > :is(thead, tbody, tfoot) > tr > :is(td, th) {
  border: 1px solid black;
}

/* 15.3.10 Form controls; 15.5 their widgets (the inside is the engine's text) */
input, select, button, textarea {
  display: inline-block;
  letter-spacing: initial; word-spacing: initial; text-transform: initial; text-shadow: initial;
}
[tabindex]:focus-visible:not(input, select, button, textarea) { outline: 1px solid #3778d2 }
input, select, textarea { white-space: pre; color: black; background-color: white; border: 2px inset #767676; padding: 1px 2px; text-indent: initial; }
input { overflow-x: clip; }
input[type=range i] { overflow: visible; }
input[type=image i], input[type=submit i], input[type=reset i], input[type=button i] { overflow: clip; }
input[type=image i] { border: none; padding: 0; background-color: transparent; white-space: normal; }
textarea { white-space: pre-wrap; overflow-wrap: break-word; overflow: auto; }
textarea[wrap=off i] { white-space: pre; }
select { border: 1px solid #767676; padding: 0; box-sizing: border-box; line-height: normal; }
select::picker-icon { content: "\25be"; display: block; margin-inline-start: auto; }
/* 15.5.15 A list box shows its options' boxes, one row each (a drop-down box shows text only) */
option, optgroup { display: block; }
select > * { white-space: nowrap; }
select > button { display: none; }
select option { min-height: 1lh; padding-left: 2px; padding-right: 2px; }
select option br { display: none; }
select option:checked { background-color: #0078d7; color: white; }
select optgroup option { padding-inline-start: 1em; }
select optgroup > legend { padding: 0; }
input[type=hidden i] { display: none !important; }
input[type=checkbox i], input[type=radio i] { box-sizing: border-box; margin: 3px 3px 3px 4px; padding: 0; border: none; background-color: transparent; overflow: clip; line-height: 11px; font-size: 11px; text-align: center; }
input[type=radio i] { margin: 3px 3px 0 5px; }
/* A switch (input[switch]) is a track twice the mark's width: the thumb (the mark) sits at
   the inline start when off and at the end when on, so direction and state show; a disabled
   switch is faded. */
input[type=checkbox i][switch] { border-radius: 9999px; background-color: #767676; text-align: start; }
input[type=checkbox i][switch]:checked { background-color: #0075ff; text-align: end; }
input[type=checkbox i][switch]:disabled { opacity: 0.5; }
/* CSS Grid 2 §6.2: range controls are resizable, non-replaced boxes.
   The native track has an intrinsic width independent of the glyphs used
   to draw it. Keep width auto so normal and explicit stretch can size it. */
input[type=range i] { align-content: center; text-align: center; contain: inline-size; contain-intrinsic-width: 129px; margin: 2px; padding: 0; border: none; background-color: transparent; color: #767676; }
input[type=color i] { width: 50px; height: 27px; padding: 1px 2px; border: 1px solid #767676; background-color: #efefef; text-align: center; overflow: hidden; }
button, input[type=submit i], input[type=reset i], input[type=button i] { box-sizing: border-box; border: 2px outset #767676; background-color: #efefef; color: black; padding: 1px 6px; text-align: center; text-indent: initial; }
/* css-overflow-5 §2: scroll buttons look like buttons */
*::scroll-button(*) { display: inline-block; box-sizing: border-box; border: 2px outset #767676; background-color: #efefef; color: black; padding: 1px 6px; text-align: center; text-indent: initial; align-content: center; }

/* Open UI, Interest Invokers. There is no such button until the author gives it `content`. */
[interestfor]::interest-button {
  display: inline-block; box-sizing: border-box; vertical-align: middle;
  min-inline-size: 24px; min-block-size: max(24px, 1lh); padding-inline: 0.25em;
  border: 1px solid color-mix(currentColor 50%, transparent); border-radius: 4px;
  color: ButtonText; background-color: ButtonFace; cursor: help;
  line-height: normal; text-indent: initial; text-transform: initial;
  text-align: center; align-content: center;
}

/* 15.3.11 The hr element */
hr[color], hr[noshade] { border-style: solid; }
hr {
  color: gray;
  border-style: inset;
  border-width: 1px;
  margin-block: 0.5em; margin-inline: auto;
  overflow: hidden;
}

/* 15.3.12 The fieldset and legend elements */
fieldset {
  display: block;
  margin-inline: 2px;
  border: groove 2px ThreeDFace;
  padding: 0.35em 0.75em 0.625em;
}
legend { padding-inline: 2px; }

/* 15.3.13 The details and summary elements */
details, summary { display: block; }
details > summary:first-of-type { display: list-item; counter-increment: list-item 0; list-style: disclosure-closed inside; }
details[open] > summary:first-of-type { list-style-type: disclosure-open; }
details:open > summary:first-of-type { list-style-type: disclosure-open; }
details:not(:open) > summary:first-of-type { list-style-type: disclosure-closed; }
details::details-content { display: block; }
details:not(:open)::details-content { content-visibility: hidden; }

/* 15.6: layout sizes the grid's frame and nested frameset border boxes. */
frameset, frame { display: block; box-sizing: border-box; min-width: 0; min-height: 0; overflow: hidden; }
frameset { width: 100vw; height: 100vh; }
frame { width: 0; height: 0; }

/* 15.4 Replaced elements */
audio:not([controls]) { display: none !important; }
iframe { border: 2px inset; }
video { object-fit: contain; }

/* 15.5 Widgets */
meter { appearance: auto; display: inline-block; width: 5em; height: 1em; vertical-align: -0.2em;
        overflow: hidden; }

body { margin: 8px; }
"#;

/// The rules the standard adds in quirks mode (15.3.3, 15.3.8).
pub const QUIRKS_STYLESHEET: &str = r#"
form { margin-block-end: 1em; }
li:not(ol li, ul li, menu li, dir li) { list-style-position: inside; }
table {
  font-weight: initial;
  font-style: initial;
  font-size: initial;
  line-height: initial;
  white-space: initial;
  text-align: initial;
}
"#;

/// The UA style sheet, parsed once.
pub fn ua_stylesheet() -> &'static StyleSheet {
    static SHEET: OnceLock<StyleSheet> = OnceLock::new();
    SHEET.get_or_init(|| StyleSheet::parse(UA_STYLESHEET, Origin::UserAgent, None, QuirksMode::NoQuirks))
}

/// Conditional UA rules stay below user and author styles in the cascade.
pub(crate) fn widget_stylesheet() -> &'static StyleSheet {
    static SHEET: OnceLock<StyleSheet> = OnceLock::new();
    SHEET.get_or_init(|| {
        StyleSheet::parse(
            r"
        @namespace url(http://www.w3.org/1999/xhtml);
        meter { background-color: #eee }
        select option, select optgroup option {
            display: flex; gap: .5em; align-items: center; padding-inline: .5em;
            min-inline-size: 24px; min-block-size: max(24px, 1lh); white-space: nowrap;
        }
        select option:checked { color: inherit; background-color: transparent }
        select:focus-visible { outline: 1px solid #3778d2 }
        select:disabled, select:enabled option:disabled, select:enabled optgroup:disabled > legend {
            color: color-mix(currentColor 50%, transparent);
        }
        select option::before { content: '\2713' }
        select option:not(:checked)::before { visibility: hidden }
        select optgroup > legend {
            display: block; font-weight: bolder; padding-inline: .5em; min-block-size: 1lh;
        }
    ",
            Origin::UserAgent,
            None,
            QuirksMode::NoQuirks,
        )
    })
}

/// The quirks-mode additions, parsed once.
pub fn quirks_stylesheet() -> &'static StyleSheet {
    static SHEET: OnceLock<StyleSheet> = OnceLock::new();
    SHEET.get_or_init(|| StyleSheet::parse(QUIRKS_STYLESHEET, Origin::UserAgent, None, QuirksMode::Quirks))
}
