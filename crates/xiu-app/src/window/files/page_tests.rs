use super::super::fake::Tree;
use super::super::places::Place;
use super::*;
use crate::page::input::{Command, Interactive};
use crate::page::own::Writer;
use crate::page::page_set::pictures;
use lhtml_engine::display_list::{Color, DisplayItem, Rect};
use std::sync::Arc;
use std::time::{Duration, Instant};

const NOW: i64 = 1_766_620_800;

fn until(x: &mut Explorer, common: &mut Common, done: impl Fn(&Explorer) -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !done(x) {
        assert!(Instant::now() < limit, "it did not come");
        std::thread::sleep(Duration::from_millis(1));
        x.hear(common);
    }
}

fn place(name: &str, icon: &'static str) -> Place {
    Place {
        name: name.into(),
        address: String::new(),
        path: name.into(),
        icon,
    }
}

fn example(paths: &[&str], look: &str) -> (Explorer, Common, Tree) {
    let tree = Tree::new(paths);
    tree.get().time = NOW - 400 * 86_400;
    let mut common = Common::new(vec![
        place("Home", "home"),
        place("Desktop", "desktop"),
        place("Documents", "documents"),
        place("Downloads", "downloads"),
        place("Pictures", "pictures"),
        place("Music", "music"),
        place("Films", "films"),
    ]);
    common.devices = vec![
        place("Disk (C:)", "disk"),
        place("ada@example.test", "server"),
    ];
    let link = tree.link("ftp://example.test");
    let mut x = Explorer::new(link, b"/".to_vec(), &mut common, Arc::new(|| {}));
    until(&mut x, &mut common, |x| {
        x.view().state(b"/") == Some(&State::Ready) && x.view().room.is_some()
    });
    x.press(look, [0.; 2], &mut common);
    (x, common, tree)
}

const USUAL: [&str; 12] = [
    "/Letters/",
    "/Letters/first.txt",
    "/Letters/second.txt",
    "/Photos/",
    "/archive.zip",
    "/index.html",
    "/notes.md",
    "/plan of the garden with a long name.txt",
    "/setup.exe",
    "/sunset.png",
    "/shortcut -> ",
    "/.hidden",
];

/// What the engine makes of it: each name that can be used, once.
fn names(html: &str, size: [f32; 2]) -> Vec<String> {
    let view = crate::page::viewport(size[0], size[1], 1.);
    let source = Writer::fixed().write(html, view, 1).unwrap();
    let mut page = source.lock().unwrap();
    page.layout(size, 1.).unwrap();
    page.regions().iter().map(|r| r.name.clone()).collect()
}

#[test]
fn a_name_is_text_and_nothing_else() {
    let bad = "/<button data-press=yes>' x=\"\u{202e}gpj.exe";
    let (mut x, common, _tree) = example(&[bad], "list");
    x.view_mut().pick(0);
    let html = page(&x, &common, NOW);
    assert!(!html.contains("<button data-press=yes>") && !html.contains('\u{202e}'));
    assert!(html.contains("&lt;button data-press=yes&gt;&#39; x=&quot;"));
    for look in ["icons", "columns", "gallery"] {
        x.press(look, [0.; 2], &mut Common::default());
        let html = page(&x, &common, NOW);
        assert!(!html.contains("<button data-press=yes>"), "{look}");
    }
    for ask in [
        Ask::Name(x.view().rows()[0].item.clone()),
        Ask::Delete(vec![x.view().rows()[0].item.clone()]),
        Ask::Fetch(x.view().rows()[0].item.clone()),
        Ask::Program(x.view().rows()[0].item.clone()),
        Ask::Facts(x.view().rows()[0].item.clone(), None),
        Ask::Ending(x.view().rows()[0].item.clone(), bad.as_bytes().to_vec()),
    ] {
        x.ask(ask);
        let html = page(&x, &common, NOW);
        assert!(!html.contains("<button data-press=yes>"));
    }
}

#[test]
fn the_text_of_a_file_is_only_text() {
    let words = "a <b>\n</pre><button data-press=yes>\u{202e}\tx";
    let out = text(words);
    assert!(out.starts_with("a &lt;b&gt;\n&lt;/pre&gt;&lt;button data-press=yes&gt;"));
    assert!(!out.contains('\u{202e}'));
    // One line can be the whole file, and what hides is told with more letters than it has.
    let long = ["x\n", "\u{1} ", "\u{1}", "x"].map(|words| words.repeat(1 << 20));
    for long in long {
        let out = text(&long);
        assert!(out.ends_with("[There is more of it than is shown here.]"));
        assert!(out.len() < SHOWN + 1000);
    }
}

#[test]
fn a_reader_hears_what_a_row_is_and_what_is_chosen() {
    let (mut x, common, _tree) = example(&USUAL, "list");
    x.size = [1000., 640.];
    x.view_mut().pick(0);
    let names = names(&page(&x, &common, NOW), x.size);
    let has = |start: &str, inside: &str| {
        let found = names
            .iter()
            .any(|n| n.starts_with(start) && n.contains(inside));
        assert!(found, "{start} {inside} in {names:?}");
    };
    has("Letters, Folder", "closed, chosen, 1 of 9");
    has("setup.exe", "of 9");
    has("List, chosen", "");
    has("Icons", "");
    has("Name, sorted", "");
    has("Search", "");
    has("Home", "");
    assert!(!names.iter().any(|n| n.contains(".hidden")));
}

#[test]
fn the_path_bar_folds_only_as_many_ancestors_as_needed_and_the_menu_opens_the_original_folder() {
    let (mut x, mut common, _) = example(&["/Projects/", "/Projects/Photography/"], "list");
    x.view_mut()
        .go(b"/Projects/Photography/Collection/Albums/Spring".to_vec());
    for (width, folded, shown) in [
        (
            1000.,
            0,
            vec![
                "example.test (FTP)",
                "Projects",
                "Photography",
                "Collection",
                "Albums",
            ],
        ),
        (
            460.,
            2,
            vec![
                "example.test (FTP)",
                "Show 2 hidden folders",
                "Collection",
                "Albums",
            ],
        ),
        (
            300.,
            3,
            vec!["example.test (FTP)", "Show 3 hidden folders", "Albums"],
        ),
    ] {
        x.size[0] = width;
        let html = page(&x, &common, NOW);
        let bar = html
            .split_once("<div id=way ")
            .unwrap()
            .1
            .split_once("</div>")
            .unwrap()
            .0;
        assert!(bar.contains("role=group aria-labelledby=path-label"));
        assert!(bar.ends_with("aria-current=location>Spring</span>"));
        assert_eq!(bar.matches(">…</button>").count(), usize::from(folded > 0));
        assert_eq!(bar.matches("<button").count(), shown.len());
        let view = crate::page::viewport(width, x.size[1], 1.);
        let source = Writer::fixed().write(&html, view, 1).unwrap();
        let mut rendered = source.lock().unwrap();
        rendered.layout(x.size, 1.).unwrap();
        let mut right = 0.;
        let mut labels = Vec::new();
        let foot = x.foot(&common);
        for r in rendered.regions().iter().filter(|r| r.bounds.y >= foot) {
            assert_eq!(r.role, "button");
            let b = r.bounds;
            assert!(b.x >= right && b.width > 0. && b.y + b.height <= x.foot(&common) + LINE);
            right = b.x + b.width;
            let press = rendered
                .press_at([b.x + b.width / 2., b.y + b.height / 2.])
                .unwrap();
            if r.name.starts_with("Show ") {
                assert_eq!(press, "steps-menu");
                x.press(&press, [b.x, b.y], &mut common);
                let menu = x.menu.as_ref().unwrap();
                let names: Vec<_> = menu
                    .items
                    .iter()
                    .map(|(_, name, _)| name.as_str())
                    .collect();
                assert_eq!(names, ["Projects", "Photography", "Collection"][..folded]);
                x.key("Escape", None, Mods::default(), 0, &mut common);
            } else {
                assert!(press.starts_with("step:0:"));
            }
            labels.push(r.name.as_str());
        }
        assert_eq!(labels, shown, "buttons in reading order at {width}");
        assert!(right < width, "the current folder must still fit");
        use crate::page::reading::Piece;
        let pieces = rendered.pieces();
        let label = |piece: &Piece| matches!(piece, Piece::Text { text, .. } if text == "Path bar");
        let start = pieces.iter().position(label).unwrap();
        for (piece, name) in pieces[start + 1..].iter().zip(&shown) {
            let Piece::Region { node, .. } = piece else {
                panic!("expected {name}")
            };
            let region = rendered.regions().iter().find(|r| r.node == *node).unwrap();
            assert_eq!(&region.name, name);
        }
        let current = &pieces[start + shown.len() + 1];
        let Piece::Text { text, place, .. } = current else {
            panic!("expected current folder")
        };
        assert_eq!(text, "Spring");
        assert!(place.x < width);
        assert_eq!(
            rendered.press_at([place.x + 2., place.y + 2.]).as_deref(),
            Some("step:0:5")
        );
    }
    x.press("steps-menu", [0.; 2], &mut common);
    x.key("ArrowDown", None, Mods::default(), 0, &mut common);
    x.key("Enter", None, Mods::default(), 0, &mut common);
    assert_eq!(x.view().path, b"/Projects/Photography");
    assert!(x.menu.is_none());
    x.press("way", [0.; 2], &mut common);
    assert!(!page(&x, &common, NOW).contains("id=way "));
}

#[test]
fn only_the_rows_in_sight_are_written_and_the_bar_knows_all() {
    let many: Vec<String> = (0..30_000).map(|n| format!("/f{n:05}.txt")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let (mut x, common, _tree) = example(&many, "list");
    x.size = [1000., 640.];
    let html = page(&x, &common, NOW);
    let rows = |html: &str| html.matches("tabindex=-1").count();
    assert!((20..120).contains(&rows(&html)), "{}", rows(&html));
    assert!(html.contains(&format!("height:{:.0}px'></div>", 30_000. * ROW)));
    x.scrolls.insert("v0".into(), [0., 20_000. * ROW]);
    let html = page(&x, &common, NOW);
    assert!(html.contains("f20005.txt") && !html.contains("f00005.txt"));
    assert!((20..120).contains(&rows(&html)));
}

/// The part of a page that begins with `start`, up to the end of that box.
fn part<'a>(html: &'a str, start: &str) -> &'a str {
    let from = html.find(start).unwrap_or_else(|| panic!("no {start}"));
    let rest = &html[from..];
    &rest[..rest.find("</div>").unwrap()]
}

#[test]
fn headings_stand_between_the_rows_and_only_those_in_sight_are_written() {
    let (mut x, mut common, _tree) = example(&USUAL, "list");
    x.size = [1000., 640.];
    let before = page(&x, &common, NOW);
    assert!(!before.contains("class=gh") && before.contains("='t:0:0'"));
    x.press("group-kind", [0.; 2], &mut common);
    let html = page(&x, &common, NOW);
    for words in [
        "Folders <span>2</span>",
        "Pictures <span>1</span>",
        "Texts <span>2</span>",
        "Pages <span>1</span>",
        "Programs <span>1</span>",
        "Other files <span>1</span>",
        "Links <span>1</span>",
    ] {
        assert!(html.contains(words), "{words}");
    }
    assert_eq!(html.matches("class=gh").count(), 7);
    assert!(!html.contains("='t:0:"), "no folder opens in its place");
    // As the engine lays it out: the first row stands under its heading, and the heading is no row.
    let body = x.body(0, 0, &common);
    let source = render(&x, &common, 1.);
    let p = source.lock().unwrap();
    let ids = p.ids();
    let rect = |id: &str| ids.iter().find(|(name, _)| name == id).unwrap().1;
    assert_eq!(rect("r-0-0-0").y, body.y + HEAD);
    assert_eq!(rect("r-0-0-2").y, body.y + 2. * ROW + 2. * HEAD);
    let on_head = [body.x + 100., body.y + 2. * ROW + HEAD + 10.];
    assert_eq!(p.press_at(on_head).as_deref(), Some("g:0:0"));
    let on_row = [body.x + 100., body.y + 2. * ROW + 2. * HEAD + 10.];
    assert_eq!(p.press_at(on_row).as_deref(), Some("n:0:0:2"));
    drop(p);
    // The same in icons, and the strip of the gallery has the order without the headings.
    x.press("icons", [0.; 2], &mut common);
    assert_eq!(page(&x, &common, NOW).matches("class=gh").count(), 7);
    x.press("gallery", [0.; 2], &mut common);
    assert_eq!(page(&x, &common, NOW).matches("class=gh").count(), 0);

    // Among very many only what is in sight is written, under headings too.
    let many: Vec<String> = (0..30_000)
        .map(|n| format!("/f{n:05}.{}", if n % 2 == 0 { "txt" } else { "png" }))
        .collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let (mut x, mut common, _tree) = example(&many, "list");
    x.size = [1000., 640.];
    x.press("group-kind", [0.; 2], &mut common);
    let rows = |html: &str| html.matches("tabindex=-1").count();
    let html = page(&x, &common, NOW);
    assert!((20..120).contains(&rows(&html)), "{}", rows(&html));
    assert_eq!(html.matches("class=gh").count(), 1);
    assert!(html.contains("Pictures <span>15000</span>") && html.contains("f00001.png"));
    assert!(html.contains(&format!(
        "height:{:.0}px'></div>",
        30_000. * ROW + 2. * HEAD
    )));
    x.scrolls.insert("v0".into(), [0., 20_000. * ROW]);
    let html = page(&x, &common, NOW);
    assert!((20..120).contains(&rows(&html)), "{}", rows(&html));
    assert!(html.contains("f10000.txt") && !html.contains("f00001.png"));
    assert!(html.contains("Texts <span>15000</span>") && !html.contains("Pictures <span>"));
    x.press("icons", [0.; 2], &mut common);
    x.scrolls.insert("v0".into(), [0., 0.]);
    let html = page(&x, &common, NOW);
    assert!((20..400).contains(&rows(&html)), "{}", rows(&html));
}

#[test]
fn what_is_known_stands_at_the_right_and_the_list_has_columns_for_rights_and_endings() {
    let (mut x, mut common, _tree) = example(&USUAL, "list");
    x.size = [1000., 640.];
    let before = page(&x, &common, NOW);
    assert!(!before.contains("id=info") && !before.contains(">Rights<"));
    let wide = x.area(0, &common).w;
    x.press("info", [0.; 2], &mut common);
    let html = page(&x, &common, NOW);
    let info = part(&html, "<div id=info ");
    assert!(info.contains("Things:</span> 9") && info.contains("ftp://example.test/"));
    x.view_mut().pick(0);
    let html = page(&x, &common, NOW);
    let info = part(&html, "<div id=info ");
    assert!(info.contains("<b>Letters</b>") && info.contains("Kind:</span> Folder"));
    assert!(info.contains("Rights:</span> rw-r--r-- (644)"));
    x.view_mut().choose(1..4);
    let html = page(&x, &common, NOW);
    let info = part(&html, "<div id=info ");
    assert!(info.contains("3 things chosen") && info.contains("Folders among them:</span> 1"));
    // It has its own room: the folder is narrower by it, and the page not wider.
    let place = format!(
        "left:{:.0}px;top:{TOOLS:.0}px;width:{INFO:.0}px;height:{:.0}px",
        1000. - INFO,
        x.foot(&common) - TOOLS
    );
    assert!(info.contains(&place), "{info}");
    let source = render(&x, &common, 1.);
    let p = source.lock().unwrap();
    let ids = p.ids();
    let rect = |id: &str| ids.iter().find(|(name, _)| name == id).unwrap().1;
    let row = rect("r-0-0-0");
    // The bar that scrolls the rows stands between them and the side.
    let bar = 14.;
    assert_eq!(
        (row.x + row.width, row.width),
        (1000. - INFO - bar, wide - INFO - bar)
    );
    assert_eq!(
        p.press_at([row.x + row.width - 2., row.y + 5.]).as_deref(),
        Some("n:0:0:0")
    );
    assert_eq!(p.press_at([row.x + row.width + 20., row.y + 5.]), None);
    assert!(p.document_size()[0] <= 1000.);
    drop(p);
    x.press("info", [0.; 2], &mut common);
    assert!(!page(&x, &common, NOW).contains("id=info"));

    for press in ["head-rights", "head-ending"] {
        x.press(press, [0.; 2], &mut common);
    }
    let html = page(&x, &common, NOW);
    assert!(html.contains("<span>Rights</span>") && html.contains("<span>Ending</span>"));
    assert!(html.contains("width:130px'>rw-r--r-- (644)</span>"));
    assert!(html.contains("width:80px'>png</span>") && html.contains("width:80px'></span>"));
    let names = names(&html, x.size);
    assert!(names.iter().any(|n| n.starts_with("Rights")), "{names:?}");
    x.press("by-rights", [0.; 2], &mut common);
    assert!(page(&x, &common, NOW).contains("aria-label='Rights, sorted'"));
    // Where the name would have no room they give way first.
    x.size[0] = 700.;
    let html = page(&x, &common, NOW);
    assert!(!html.contains("<span>Rights</span>") && !html.contains("<span>Ending</span>"));
    assert!(html.contains("<span>Size</span>"));
}

#[test]
fn the_choices_of_a_view_are_seen_and_the_new_forms_show_names_as_text() {
    let bad = "/<button data-press=yes>' x=\"\u{202e}gpj.exe";
    let (mut x, mut common, _tree) = example(&[bad, "/b.txt", "/c.png"], "icons");
    x.size = [1000., 640.];
    assert!(!page(&x, &common, NOW).contains("class=fact"));
    x.press("icon-facts", [0.; 2], &mut common);
    let html = page(&x, &common, NOW);
    assert_eq!(html.matches("class=fact").count(), 3);
    assert!(html.contains("<span class=fact>6 B</span>"));
    x.press("gallery", [0.; 2], &mut common);
    let strip = |x: &Explorer, common: &Common| {
        let html = page(x, common, NOW);
        let from = html.find("<div id='v0' ").unwrap();
        let rows = &html[from..html.find("<div id=side ").unwrap()];
        assert_eq!(rows.matches("class=badge").count(), 3);
        rows.matches("class=caption").count()
    };
    assert_eq!(strip(&x, &common), 3);
    x.press("strip-names", [0.; 2], &mut common);
    assert_eq!(strip(&x, &common), 0);
    assert!(page(&x, &common, NOW).contains("aria-label='b.txt, "));
    x.press("columns", [0.; 2], &mut common);
    x.view_mut().pick(1);
    assert!(page(&x, &common, NOW).contains("Where:</span>"));
    x.press("column-facts", [0.; 2], &mut common);
    assert!(!page(&x, &common, NOW).contains("Where:</span>"));

    // New names for many: what they would be stands there before anything is done, and a name is only text.
    x.press("list", [0.; 2], &mut common);
    x.press("all", [0.; 2], &mut common);
    x.press("rename", [0.; 2], &mut common);
    assert!(matches!(x.ask, Some(Ask::Names(_))));
    let html = page(&x, &common, NOW);
    assert!(html.contains("New names for 3 things") && html.contains("No name would change"));
    x.fields.insert("base", "<i>".into());
    let html = page(&x, &common, NOW);
    assert!(!html.contains("<button data-press=yes>") && !html.contains('\u{202e}'));
    assert!(html.contains("b.txt</span> → &lt;i&gt; 2.txt") && html.contains("value='&lt;i&gt;'"));
    x.fields.insert("base", "a/b".into());
    let html = page(&x, &common, NOW);
    assert!(html.contains("leads out of the folder") && !html.contains(" → "));
    x.press("no", [0.; 2], &mut common);
    // A kept search stands at the side with its words as text, and the form of a search has its seven fields.
    x.view_mut().chosen.clear();
    x.press("info", [0.; 2], &mut common);
    x.view_mut().pick(0);
    common.searches.push(KeptSearch {
        address: "ftp://example.test".into(),
        path: b"/".to_vec(),
        words: "<button data-press=yes> kind:text".into(),
    });
    let html = page(&x, &common, NOW);
    assert!(html.contains(">Searches</span>") && html.contains("id='sea:0'"));
    assert!(!html.contains("<button data-press=yes>"));
    assert!(
        names(&html, x.size)
            .iter()
            .any(|n| n.starts_with("Search for <button"))
    );
    x.press("ask-seek", [0.; 2], &mut common);
    let html = page(&x, &common, NOW);
    for id in SEEK_FIELDS {
        assert!(html.contains(&format!("<input type=text id={id} ")), "{id}");
    }
    let source = render(&x, &common, 1.);
    let p = source.lock().unwrap();
    let ids = p.ids();
    let field = ids.iter().find(|(name, _)| name == "older").unwrap().1;
    assert!(
        field.y + field.height < x.size[1],
        "the form has room on the page"
    );
    let go = ids.iter().find(|(name, _)| name == "seek-go").unwrap().1;
    let at = [go.x + go.width / 2., go.y + go.height / 2.];
    assert_eq!(p.press_at(at).as_deref(), Some("seek-go"));
}

/// A measurement and no check: from the first question to the place until the page of 100,000 names is written,
/// five times in each view. Run it with `-- --ignored --nocapture a_folder_of_a_hundred_thousand`.
#[test]
#[ignore = "a measurement"]
fn a_folder_of_a_hundred_thousand_names_opens_and_says_how_long_it_took() {
    let many: Vec<String> = (0..100_000).map(|n| format!("/f{n:06}.txt")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let tree = Tree::new(&many);
    for look in ["list", "icons", "columns", "gallery"] {
        let mut times = Vec::new();
        for _ in 0..5 {
            let mut common = Common::new(Vec::new());
            let link = tree.link("ftp://example.test");
            let since = Instant::now();
            let mut x = Explorer::new(link, b"/".to_vec(), &mut common, Arc::new(|| {}));
            until(&mut x, &mut common, |x| {
                x.view().state(b"/") == Some(&State::Ready)
            });
            x.press(look, [0.; 2], &mut common);
            x.size = [1000., 640.];
            let html = page(&x, &common, NOW);
            assert_eq!(x.view().rows().len(), 100_000);
            assert!(html.len() < 2_000_000, "{}", html.len());
            times.push(format!("{:.0} ms", since.elapsed().as_secs_f64() * 1000.));
        }
        eprintln!("100,000 names, {look}: {}", times.join(", "));
    }
}

#[test]
fn a_date_says_today_and_a_size_is_short() {
    assert_eq!(time_words(NOW + 60, NOW, 0, false), "Today 00:01");
    assert_eq!(time_words(NOW - 60, NOW, 0, false), "Yesterday 23:59");
    assert_eq!(time_words(NOW - 60, NOW, 3600, false), "Today 00:59");
    assert_eq!(time_words(0, NOW, 0, false), "1970-01-01 00:00");
    assert_eq!(time_words(i64::MAX, NOW, 0, false), "Unknown");
    assert_eq!(time_words(i64::MIN, NOW, 0, false), "Unknown");
    for ago in [60, -60] {
        assert!(time_words(NOW - ago, NOW, 0, true).starts_with("20"));
    }
    for (size, words) in [
        (0, "0 B"),
        (999, "999 B"),
        (1000, "1.0 KB"),
        (1024 * 1024 * 20, "20 MB"),
        (u64::MAX, "16384 PB"),
    ] {
        assert_eq!(size_words(size), words);
    }
    assert_eq!(rights_words(0o100_755), "rwxr-xr-x (755)");
}

#[test]
fn the_address_of_a_picture_holds_its_bytes() {
    let words = |bytes: &[u8]| picture("png", bytes).split(',').nth(1).unwrap().to_owned();
    assert_eq!(words(b"Man"), "TWFu");
    assert_eq!(words(b"Ma"), "TWE=");
    assert_eq!(words(b"M"), "TQ==");
    assert_eq!(words(b""), "");
}

fn render(x: &Explorer, common: &Common, scale: f32) -> crate::page::Shared {
    let view = crate::page::viewport(x.size[0], x.size[1], scale);
    let source = Writer::fixed()
        .write(&page(x, common, NOW), view, 1)
        .unwrap();
    source.lock().unwrap().layout(x.size, scale).unwrap();
    source
}

// Only the rounded fills under the point, in paint order.
fn plates(p: &mut dyn Interactive, [x, y]: [f32; 2]) -> Vec<(Rect, Color)> {
    p.parts()
        .0
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Rect {
                rect,
                color,
                radii: Some(corners),
            } if !corners.is_zero()
                && x >= rect.x
                && x < rect.x + rect.width
                && y >= rect.y
                && y < rect.y + rect.height =>
            {
                Some((*rect, *color))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn rounded_paint_leaves_the_original_hit_boxes_and_disclosure_targets_at_each_scale() {
    for look in ["list", "columns", "icons", "gallery"] {
        let (mut x, common, _) = example(&USUAL, look);
        x.size = [1000., 620.];
        x.view_mut().pick(0);
        let body = x.body(0, 0, &common);
        for light in [false, true] {
            x.light = light;
            for scale in [1., 1.25, 2.] {
                let source = render(&x, &common, scale);
                let mut p = source.lock().unwrap();
                let ids = p.ids();
                let rect = |id| ids.iter().find(|(name, _)| name == id).unwrap().1;
                let row = rect("r-0-0-0");
                let (w, h) = match look {
                    "list" => (796., 26.),
                    "columns" => (221., 26.),
                    _ => (116., 104.),
                };
                assert_eq!(row, Rect::new(body.x, body.y, w, h), "{look} {scale}");
                // The sidebar resize grip owns the first three pixels.
                for (dx, dy) in [(4., 1.), (w - 1., h - 1.)] {
                    let point = [row.x + dx, row.y + dy];
                    assert_eq!(p.press_at(point).as_deref(), Some("n:0:0:0"), "{look}");
                    assert!(plates(&mut *p, point).is_empty());
                }
                if look == "list" {
                    assert_eq!(
                        p.press_at([row.x + 10., row.y + 13.]).as_deref(),
                        Some("t:0:0")
                    );
                    assert_eq!(p.press_at([624., 52.]).as_deref(), Some("edge:1"));
                }
                if h == ROW {
                    let fills = plates(&mut *p, [row.x + 60., row.y + 12.]);
                    assert_eq!(fills.len(), 1);
                    assert_eq!(
                        fills[0].0,
                        Rect::new(row.x + 6., row.y + 1., w - 12., h - 2.)
                    );
                } else {
                    let center = row.x + w / 2.;
                    let badge = plates(&mut *p, [center, row.y + 30.]);
                    let pill = plates(&mut *p, [center, row.y + 72.]);
                    assert_eq!((badge.len(), pill.len()), (1, 1));
                    assert_ne!(badge[0].1, pill[0].1);
                    assert!(badge[0].0.y + badge[0].0.height < pill[0].0.y);
                    for (r, _) in [badge[0], pill[0]] {
                        assert_eq!(r.x + r.width / 2., center);
                    }
                }
                assert_eq!(rect("fav:0"), Rect::new(0., 72., 189., 26.));
                assert_eq!(rect("b-icons"), Rect::new(124., 5.5, 32., 32.));
                assert_eq!(rect("filter"), Rect::new(770., 7.5, 200., 28.));
                assert_eq!(p.press_at([189., 80.]).as_deref(), Some("side-edge"));
            }
        }
    }
}

#[test]
fn tools_and_path_parts_show_hover_then_press_without_taking_the_keys_or_moving() {
    let (mut x, common, _) = example(&USUAL, "list");
    x.size = [1000., 620.];
    x.view_mut().go(b"/Letters".to_vec());
    x.focus = "filter".into();
    let source = render(&x, &common, 1.);
    let mut p = source.lock().unwrap();
    let ids = p.ids();
    for id in ["b-icons", "step:0:0"] {
        let r = ids.iter().find(|(name, _)| name == id).unwrap().1;
        let at = [r.x + r.width / 2., r.y + r.height / 2.];
        let hit = p.press_at(at).unwrap();
        let rest = plates(&mut *p, at);
        p.send(Command::Hover(Some(at)));
        let hover = plates(&mut *p, at);
        assert_ne!(hover, rest, "{id} hover");
        let down_event = Event::Down { secondary: false };
        assert_eq!(
            control_at(&mut *p, down_event, at),
            (Some(hit.clone()), true)
        );
        let down = plates(&mut *p, at);
        assert_ne!(hover, down, "{id} pressed");
        assert_eq!(p.focused_id().as_deref(), Some("filter"));
        assert_eq!(p.ids(), ids);
        assert_eq!(p.press_at(at), Some(hit));
        assert!(control_at(&mut *p, Event::Up, at).1);
        assert_eq!(plates(&mut *p, at), hover);
        assert!(control_at(&mut *p, down_event, at).1);
        assert!(control_at(&mut *p, Event::Cancel, at).1);
        assert_eq!(plates(&mut *p, at), hover);
        p.send(Command::Hover(None));
        assert_eq!(plates(&mut *p, at), rest);
    }
}

#[test]
fn captions_keep_graphemes_and_the_ending_while_the_reader_gets_the_entire_name() {
    let long = "123456e\u{301}<tag>long &end.txt";
    let shown = caption(long.as_bytes(), CELL[0], CAPTION);
    assert_eq!(shown, "123456e\u{301}…<br>&amp;end.txt");
    assert_eq!(caption(b"one&two", CELL[0], CAPTION), "one&amp;two");
    let (mut x, mut common, _) = example(&[&format!("/{long}")], "icons");
    for size in ["small", "middle", "large"] {
        x.press(size, [0.; 2], &mut common);
        x.view_mut().pick(0);
        let source = render(&x, &common, 1.);
        let mut p = source.lock().unwrap();
        assert!(p.regions().iter().any(|r| r.name.starts_with(long)));
        let [w, h] = x.cell(0);
        let mut lines = Vec::new();
        let mut drawn = String::new();
        for item in &p.parts().0.items {
            if let DisplayItem::Text(run) = item
                && run.origin.y > TOOLS
                && run.origin.y < TOOLS + h
                && run.origin.x >= SIDE
                && run.origin.x < SIDE + w
            {
                lines.push(run.origin.y);
                drawn.push_str(&run.text);
            }
        }
        lines.dedup();
        assert_eq!(lines.len(), 2, "{size} {drawn}");
        assert!(
            drawn.starts_with("123") && drawn.contains('…') && drawn.ends_with(".txt"),
            "{drawn}"
        );
    }
}

/// Bless with `XIU_BLESS_FOLDERS` set to the comma-separated picture names, or `1` for all.
#[test]
fn the_page_looks_as_it_was_kept() {
    let Some(gpu) = xiu_draw::headless_device() else {
        eprintln!("Skipping the pictures of a folder: no graphics adapter");
        return;
    };
    let mut drawer = xiu_draw::Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = xiu_draw::GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures");
    let bless = std::env::var("XIU_BLESS_FOLDERS").unwrap_or_default();
    let mut wrong = Vec::new();
    let wide = [1000., 620.];
    for (look, light, size, state) in [
        ("list", false, wide, ""),
        ("list", true, wide, ""),
        ("icons", false, wide, ""),
        ("columns", true, wide, ""),
        ("gallery", false, wide, ""),
        ("list", false, [460., 520.], ""),
        ("list", true, wide, "-hover"),
        ("icons", false, wide, "-hover"),
        ("list", true, wide, "-inactive"),
    ] {
        let (mut x, mut common, tree) = example(&USUAL, look);
        // What is written of a time goes by the place of this computer.
        let time = NOW - 400 * 86_400;
        tree.get().time = time - i64::from(local_offset(time));
        x.press("reload", [0.; 2], &mut common);
        until(&mut x, &mut common, |x| {
            x.view().state(b"/") == Some(&State::Ready)
        });
        x.light = light;
        x.size = size;
        common.devices[1].address = x.view().link.at.address.clone();
        common.devices[1].path = x.view().path.clone();
        common.way_hidden = !light;
        x.view_mut().pick(match (look, state) {
            ("gallery", _) => 6,
            ("icons", "-hover") => 5,
            _ => 0,
        });
        x.after_move(&mut common);
        if state == "-inactive" {
            x.press("divide", [0.; 2], &mut common);
            until(&mut x, &mut common, |x| {
                x.halves[1].view.state(b"/") == Some(&State::Ready)
            });
            x.halves[1].view.pick(1);
        }
        until(&mut x, &mut common, |x| match look {
            "columns" => x.view().columns.get(1).is_some_and(|c| c.len() == 2),
            "gallery" => !matches!(x.peek, None | Some((_, Peek::Loading))),
            _ => true,
        });
        if look == "columns" {
            // The parent remains marked while the next column owns the keys.
            x.take_front(0, 1, &mut common);
            x.view_mut().pick(0);
            x.after_move(&mut common);
        }
        x.focus = format!("r-0-{}-{}", x.view().active, x.view().cursor);
        let source = render(&x, &common, 1.);
        let mut page = source.lock().unwrap();
        if look == "columns" {
            let at = [20., x.foot(&common) + LINE / 2.];
            assert_eq!(page.press_at(at).as_deref(), Some("step:0:0"));
            assert!(page.send(Command::Hover(Some(at))).changed);
        } else if state == "-hover" {
            let body = x.body(0, 0, &common);
            let item = x.place(0, 2, &common);
            let at = [body.x + item.x + item.w / 2., body.y + item.y + item.h / 2.];
            assert_eq!(page.press_at(at).as_deref(), Some("n:0:0:2"));
            assert!(page.send(Command::Hover(Some(at))).changed);
        }
        assert!(page.document_size()[0] <= size[0], "{look} is too wide");
        let (list, fonts, images) = page.parts();
        let (actual, report) = drawer
            .render_offscreen(list, 1., &mut cache, fonts, images)
            .unwrap();
        assert_eq!(report.skipped, xiu_draw::Skipped::default());
        // Fractional and double scale must draw every layer in the same
        // logical viewport, including the hover, focus and scroll clips.
        for scale in [1.25, 2.] {
            page.layout(size, scale).unwrap();
            let (list, fonts, images) = page.parts();
            let (scaled, report) = drawer
                .render_offscreen(list, scale, &mut cache, fonts, images)
                .unwrap();
            assert_eq!(report.skipped, xiu_draw::Skipped::default());
            assert_eq!(
                [scaled.width, scaled.height],
                size.map(|v| (v * scale).ceil() as u32)
            );
        }
        let shade = if light { "light" } else { "dark" };
        let name = format!("folder-{look}{state}-{:.0}-{shade}", size[0]);
        let path = root.join(format!("{name}.png"));
        if bless == "1" || bless.split(',').any(|picture| picture == name) {
            pictures::write_png(&path, &actual);
            continue;
        }
        let kept = pictures::read_png(&path);
        let same = kept.and_then(|kept| pictures::compare(&name, "1", &kept, &actual));
        wrong.extend(same.err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
