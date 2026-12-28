use super::super::tests::{arrive, chord, finish, key, origin, press, texts, window};
use super::*;
use crate::page::tests::Folder;
use crate::page::web::Net;
use crate::page::web::tests::{Asked, addresses, answer, html};
use crate::tab::tests::OnceStarter;
use crate::window::tests::{empty_ui, stroke};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use xiu_command::TabRequest;
use xiu_fetch::{Error, Page};

const HOME: &str = "https://demo.example.org/";
const ALT: ModifiersState = ModifiersState::ALT;

/// A window that shows the site itself, on the page of a new tab, and a web that answers with this.
fn opened(
    web: impl Fn(&str, Option<&str>) -> Result<Page, Error> + Send + Sync + 'static,
) -> (Xiu<()>, Asked) {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.html.fix_for_tests();
    let (net, asked) = Net::of(move |address, etag, _| web(address, etag));
    x.html.loader.net = net;
    x.pointer.set_size((900, 700));
    let shell = x.shell.as_mut().unwrap();
    shell.set_overlay(false);
    shell.set_offers(vec![]);
    shell.restore_sites(Some("demo.example.org"));
    x.start_text();
    x.sync_surfaces();
    (x, asked)
}

fn open(x: &mut Xiu<()>, text: &str) {
    let none = OnceStarter::unavailable();
    let host = tabs::Launchers {
        shell: &none,
        wsl: &none,
        ssh: &none,
        telnet: &none,
    };
    x.open_text(text, &host);
    finish(x);
    x.sync_surfaces();
    x.follow_overlay();
}

/// Follows the link that `Tab` reaches after this many presses.
fn follow(x: &mut Xiu<()>, tabs: usize) {
    for _ in 0..tabs {
        press(x, "Tab");
    }
    press(x, "Enter");
    finish(x);
    x.sync_surfaces();
}

fn step(x: &mut Xiu<()>, arrow: &str) {
    key(x, arrow, ALT);
    finish(x);
    x.sync_surfaces();
}

fn label(x: &Xiu<()>) -> String {
    x.surfaces.tabs.order[0].name().to_owned()
}

fn address(x: &Xiu<()>) -> String {
    of(x.html.source.as_ref().unwrap()).unwrap().address
}

fn lines(x: &Xiu<()>) -> Vec<String> {
    x.surfaces.tab_lines(x.surfaces.tabs.order[0].id).unwrap()
}

/// Every way to type the site leads to a tab of Xiu, and any other address to the browser as before.
#[test]
fn the_site_opens_in_a_tab_and_any_other_in_the_browser() {
    for typed in [
        "demo.example.org",
        "https://demo.example.org",
        "https://demo.example.org/",
    ] {
        let (mut x, asked) = opened(|address, _| Ok(html(address, "<title>Demo</title><p>Hello")));
        open(&mut x, typed);
        assert_eq!(texts(&x), "Hello", "{typed}");
        assert_eq!(addresses(&asked), [HOME]);
        assert!(x.viewer_actions.is_empty());
        assert_eq!(
            (x.surfaces.tabs.order.len(), x.surfaces.picker()),
            (1, None)
        );
        assert_eq!(lines(&x), ["page", HOME]);
    }
    // A typed address without encryption is refused, as before.
    for (other, sent) in [
        ("https://a.test/", 1),
        ("http://demo.example.org/", 0),
        ("https://demo.example.org.a.test/", 1),
        ("https://demo.example.org:444/", 1),
    ] {
        let (mut x, asked) = opened(|address, _| Ok(html(address, "")));
        open(&mut x, other);
        assert!(addresses(&asked).is_empty(), "{other}");
        assert_eq!(x.viewer_actions.len(), sent, "{other}");
    }
}

/// The list is the user's: a host that is taken off it goes to the browser, one that is added opens here, and the
/// next window has the same list.
#[test]
fn the_list_of_the_preferences_decides() {
    let (mut x, asked) = opened(|address, _| Ok(html(address, "")));
    x.shell.as_mut().unwrap().choose_sites("a.test").unwrap();
    x.keep_row();
    let kept = x.store.load_sites().unwrap();
    assert_eq!(kept.as_deref(), Some("a.test"));
    open(&mut x, HOME);
    assert_eq!((addresses(&asked).len(), x.viewer_actions.len()), (0, 1));
    open(&mut x, "a.test");
    assert_eq!(addresses(&asked), ["https://a.test/"]);
}

/// The path and the question of an address can be private, so the last sessions keep the host alone.
#[test]
fn only_the_host_is_kept() {
    let (mut x, _) = opened(|address, _| Ok(html(address, "<p>Hello")));
    open(&mut x, "https://demo.example.org/reset?key=SECRET#part");
    let kept = x.store.load_recent().unwrap().unwrap();
    assert_eq!(kept, "on a:https://demo.example.org");
}

/// The window's first line begins with the host that the connection proved, whatever the page calls itself.
#[test]
fn the_host_stands_before_the_title() {
    let title = "bank.test   \u{202e}Sign in";
    let body = format!(
        "<title>{title}</title><img src='https://a.test/a.png'><img src='http://b.test/b.png'>"
    );
    let (mut x, _) = opened(move |address, _| Ok(html(address, &body)));
    open(&mut x, HOME);
    let name = x.surfaces.page_name.clone().unwrap();
    assert_eq!(name, "demo.example.org   bank.test Sign in");
    assert_eq!(label(&x), "bank.test Sign in", "the tab has the title");
    let left_out = "2 files from other places were left out";
    assert_eq!(lines(&x), ["page", HOME, left_out]);
    assert_eq!(x.surfaces.page_notice.as_deref(), Some(left_out));
    assert_eq!(x.front_title(), name);
    // The page is not seen now, and the first line still says whose tab this is.
    x.keyboard.page.open_keyboard();
    assert!(!x.html_visible());
    assert_eq!(x.front_title(), name);
}

/// What a page left out is said over that page, and not over another tab that is in front when it comes.
#[test]
fn a_notice_stays_with_its_tab() {
    let (mut x, _) = opened(|address, _| {
        let body = "<a href=b.html>b</a><img src='https://a.test/a.png'>";
        Ok(html(address, body))
    });
    open(&mut x, HOME);
    x.surfaces.page_notice = None;
    press(&mut x, "Tab");
    press(&mut x, "Enter");
    assert!(x.html.pending.is_some());
    x.new_tab(true, &tabs::Launchers::native());
    finish(&mut x);
    assert_eq!(x.surfaces.tabs.order.len(), 2);
    assert_eq!(lines(&x)[1], format!("{HOME}b.html"), "it has loaded");
    assert_eq!(x.surfaces.page_notice, None);
}

/// One comes back to the place where one was, also when the address names a part. A redirect can name one, too.
#[test]
fn a_page_that_comes_again_keeps_its_place() {
    let (mut x, _) = opened(|address, _| {
        let body = "<p>Top</p><div style='height:3000px'></div><p id=mid>Middle\
            <div style='height:2000px'></div>";
        Ok(match address.ends_with("old") {
            true => html("https://demo.example.org/new#mid", body),
            false => html(address, body),
        })
    });
    open(&mut x, "https://demo.example.org/old");
    assert!(origin(&x)[1] > 2900., "the part that the redirect names");
    assert_eq!(address(&x), "https://demo.example.org/new#mid");
    press(&mut x, "Home");
    arrive(&mut x);
    assert_eq!(origin(&x)[1], 0.);
    x.page_action(menu::Action::ReloadPage);
    finish(&mut x);
    x.sync_surfaces();
    assert_eq!(origin(&x)[1], 0., "a fresh load does not move the page");
    assert_eq!(address(&x), "https://demo.example.org/new#mid");
}

/// A redirect within the site is where the page is. One that leaves the site is not followed.
#[test]
fn a_redirect_does_not_leave_the_site() {
    let (mut x, _) = opened(|address, _| match address {
        HOME => Ok(html("https://demo.example.org/new/", "<p>Moved")),
        _ => Err(Error::LeftOrigin),
    });
    open(&mut x, HOME);
    assert_eq!(address(&x), "https://demo.example.org/new/");
    open(&mut x, "https://demo.example.org/away");
    assert!(texts(&x).contains("another site"), "{}", texts(&x));
}

/// Links of the site stay in the tab. Back and forward find the page, its part and its place again.
#[test]
fn links_parts_back_and_forward() {
    let (mut x, asked) = opened(|address, _| {
        Ok(html(
            address,
            match address {
                HOME => {
                    "<a href='#low'>Low</a> <a href=next.html#mid>Next</a>\
                    <div style='height:3000px'></div><p id=low>Lowest</p><div style='height:2000px'></div>"
                }
                _ => {
                    "<p>Second</p><div style='height:3000px'></div><p id=mid>Middle\
                    <div style='height:2000px'></div>"
                }
            },
        ))
    });
    open(&mut x, HOME);
    follow(&mut x, 1);
    let low = origin(&x)[1];
    assert!(low > 2900., "{low}");
    assert_eq!(address(&x), format!("{HOME}#low"));
    assert_eq!(addresses(&asked).len(), 1, "a part is there already");
    step(&mut x, "ArrowLeft");
    assert_eq!((origin(&x)[1], address(&x).as_str()), (0., HOME));
    step(&mut x, "ArrowRight");
    assert_eq!(origin(&x)[1], low);
    step(&mut x, "ArrowLeft");
    follow(&mut x, 1);
    assert_eq!(addresses(&asked)[1], format!("{HOME}next.html"));
    assert!(texts(&x).contains("Second"));
    assert!(origin(&x)[1] > 2900., "it opens at the part");
    assert_eq!(x.surfaces.tabs.order.len(), 1, "in the same tab");
    step(&mut x, "ArrowRight");
    assert!(texts(&x).contains("Second"), "a link ends the way forward");
    step(&mut x, "ArrowLeft");
    assert!(texts(&x).contains("Next"));
    step(&mut x, "ArrowRight");
    assert!(texts(&x).contains("Second"));
    assert!(x.viewer_actions.is_empty());
}

/// A page can name anything in a link. What is no web address does nothing, another site is asked about first, and
/// nothing opens a tab, a session, a program or a file.
#[test]
fn a_hostile_link_opens_nothing() {
    for href in [
        "file:///C:/Windows/win.ini",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,<p>x",
        "ssh://a.test",
        "shell://",
        "wsl://",
        "sftp://a.test/",
        "ms-settings:",
        "xiu:tab",
        "https://ada:word@demo.example.org/",
    ] {
        let body = format!("<p>Here <a href='{href}'>go</a>");
        let (mut x, asked) = opened(move |address, _| Ok(html(address, &body)));
        open(&mut x, HOME);
        follow(&mut x, 1);
        assert!(texts(&x).contains("Here"), "{href}");
        assert_eq!(addresses(&asked), [HOME], "{href}");
        assert!(x.html.link.is_none() && x.surfaces.menu.is_none(), "{href}");
        assert!(x.viewer_actions.is_empty(), "{href}");
        assert_eq!(x.surfaces.tabs.order.len(), 1, "{href}");
    }
    for (body, to) in [
        ("<a href='https://a.test/x'>go</a>", "https://a.test/x"),
        (
            "<a href='http://demo.example.org/'>go</a>",
            "http://demo.example.org/",
        ),
        (
            "<base href='https://a.test/'><a href=y>go</a>",
            "https://a.test/y",
        ),
    ] {
        let (mut x, asked) = opened(move |address, _| Ok(html(address, body)));
        open(&mut x, HOME);
        follow(&mut x, 1);
        assert_eq!(x.html.link.as_deref(), Some(to));
        assert!(x.viewer_actions.is_empty(), "not before the answer");
        assert_eq!(addresses(&asked), [HOME]);
        assert!(x.html_answer(MenuOutcome::Activate(menu::Action::OpenLink)));
        assert_eq!(x.viewer_actions.len(), 1);
    }
}

/// The buttons of Xiu's own pages have names. A page that uses the same ones has no such buttons.
#[test]
fn a_page_has_no_buttons_of_the_window_and_sends_no_form() {
    let (mut x, asked) = opened(|address, _| {
        Ok(html(
            address,
            "<button data-press='web:browser'>One</button><button data-press='web:again'>Two</button>\
            <form action='/send' method=post><input name=a value=b><button>Send</button></form>",
        ))
    });
    open(&mut x, HOME);
    follow(&mut x, 1);
    follow(&mut x, 1);
    assert_eq!(addresses(&asked), [HOME]);
    assert!(x.viewer_actions.is_empty());
    for _ in 0..2 {
        press(&mut x, "Tab");
    }
    press(&mut x, "Enter");
    let menu = x
        .surfaces
        .menu
        .take()
        .expect("it says that forms are not sent");
    let said = &menu.title_lines;
    assert!(said[0].contains("not sent"), "{said:?}");
    assert_eq!(addresses(&asked), [HOME]);
}

/// A download is not fetched, a page behind a sign-in is not shown, and both can go to the browser.
#[test]
fn a_download_and_a_sign_in_are_offered_to_the_browser() {
    let (mut x, asked) = opened(|address, _| {
        Ok(match address {
            HOME => html(
                address,
                "<a href=a.zip>Zip</a> <a href=/rutorrent/>Torrents</a>",
            ),
            _ => answer(address, 401, "text/html", "<p>Sign in"),
        })
    });
    open(&mut x, HOME);
    follow(&mut x, 1);
    let menu = x.surfaces.menu.as_ref().unwrap();
    assert!(menu.title_lines[0].contains("download"));
    assert!(x.html_answer(MenuOutcome::Activate(menu::Action::OpenLink)));
    assert_eq!(x.viewer_actions.len(), 1);
    assert_eq!(addresses(&asked), [HOME], "it is not fetched");
    follow(&mut x, 1);
    assert!(texts(&x).contains("sign-in"), "{}", texts(&x));
    assert!(x.press_site(BROWSER));
    let wanted = "https://demo.example.org/rutorrent/";
    let sent = format!("{:?}", x.viewer_actions);
    assert!(
        x.viewer_actions.len() == 2 && sent.contains(wanted),
        "{sent}"
    );
    step(&mut x, "ArrowLeft");
    assert!(texts(&x).contains("Zip"), "back to where one was");
    // A file that does not say so in its name.
    let (mut x, _) = opened(|address, _| Ok(answer(address, 200, "application/x-tar", "x")));
    open(&mut x, HOME);
    assert!(texts(&x).contains("download"), "{}", texts(&x));
}

/// A failed load is a page of Xiu's own with the reason. "Try again" loads the page once more.
#[test]
fn a_failure_says_why_and_can_be_tried_again() {
    static UP: AtomicBool = AtomicBool::new(false);
    let (mut x, asked) = opened(|address, _| match UP.load(Ordering::Relaxed) {
        true => Ok(html(address, "<p>Here now")),
        false => Err(Error::Silent),
    });
    open(&mut x, HOME);
    let shown = texts(&x).replace('|', " ");
    assert!(shown.contains("the server stopped answering"), "{shown}");
    assert!(
        shown.contains("Try again") && shown.contains(HOME),
        "{shown}"
    );
    let name = x.surfaces.page_name.clone().unwrap();
    assert!(name.starts_with("demo.example.org   "), "{name}");
    UP.store(true, Ordering::Relaxed);
    // The button has the keys as the page opens.
    press(&mut x, "Enter");
    finish(&mut x);
    assert_eq!(texts(&x), "Here now");
    assert_eq!(addresses(&asked), [HOME, HOME]);
    // A page that is made over for a new tab forgets where it came from.
    UP.store(false, Ordering::Relaxed);
    open(&mut x, HOME);
    x.new_tab(true, &tabs::Launchers::native());
    x.sync_surfaces();
    assert!(of(x.html.source.as_ref().unwrap()).is_none());
}

/// A fresh load asks with the ETag. The server that has nothing newer sends nothing, and the page is drawn from what
/// there was. Nothing is asked for in between.
#[test]
fn a_fresh_load_asks_for_a_newer_version() {
    static NEW: AtomicBool = AtomicBool::new(false);
    let (mut x, asked) = opened(|address, etag| {
        let (body, tag) = match NEW.load(Ordering::Relaxed) {
            true => ("<p>New", "\"2\""),
            false => ("<p>Old", "\"1\""),
        };
        let mut page = html(address, body);
        page.etag = Some(tag.into());
        if etag == Some(tag) {
            (page.status, page.bytes) = (304, vec![]);
        }
        Ok(page)
    });
    open(&mut x, HOME);
    for (new, shown, sent) in [
        (false, "Old", "\"1\""),
        (true, "New", "\"1\""),
        (true, "New", "\"2\""),
    ] {
        NEW.store(new, Ordering::Relaxed);
        x.poll_html(1 << 40, &mut None);
        let before = asked.lock().unwrap().len();
        let route = x.route_stroke(&chord("KeyR", "R"), false, false);
        assert_eq!(route, TabKey::Consumed);
        finish(&mut x);
        x.sync_surfaces();
        assert_eq!(texts(&x), shown);
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), before + 1);
        assert_eq!(asked.last().unwrap().1.as_deref(), Some(sent));
    }
}

/// A server that does not answer holds nothing: the window goes on with the old page, and `Esc` breaks the fetch off.
#[test]
fn the_window_does_not_wait_and_escape_stops_the_fetch() {
    let (mut x, _) = opened(|address, _| Ok(html(address, "<p>Old <a href=slow>slow</a>")));
    open(&mut x, HOME);
    let stopped = std::sync::Arc::new(Mutex::new(None));
    let seen = stopped.clone();
    let (net, asked) = Net::of(move |_, _, stop| {
        *seen.lock().unwrap() = Some(stop.clone());
        while !stop.is_stopped() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Err(Error::Stopped)
    });
    x.html.loader.net = net;
    press(&mut x, "Tab");
    press(&mut x, "Enter");
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while addresses(&asked).is_empty() {
        assert!(std::time::Instant::now() < limit);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    x.poll_html(1 << 40, &mut None);
    let notice = x.surfaces.page_notice.clone().unwrap();
    assert!(notice.contains("Esc cancels"), "{notice}");
    assert!(texts(&x).contains("Old"), "the old page stays");
    let route = x.route_stroke(&stroke("Escape", "Escape"), false, false);
    assert_eq!(route, TabKey::Consumed);
    assert!(x.html.pending.is_none() && x.surfaces.page_notice.is_none());
    let stop = stopped.lock().unwrap().clone().unwrap();
    assert!(stop.is_stopped(), "the connection is broken off");
    assert!(texts(&x).contains("Old"));
}

/// `--page https://…` is a page of the list, or it says what to do. It is never taken for a file.
#[test]
fn a_window_starts_with_the_site() {
    for (given, count) in [(HOME, 1), ("https://a.test/", 0), ("https://", 0)] {
        let (mut x, asked) = opened(|address, _| Ok(html(address, "<p>Hello")));
        x.html.startup = Some(given.into());
        x.start_html();
        finish(&mut x);
        x.sync_surfaces();
        assert_eq!(addresses(&asked).len(), count, "{given}");
        let notice = x.surfaces.page_notice.as_deref().unwrap_or_default();
        assert_eq!(notice.contains("Sites in Xiu"), count == 0, "{notice}");
        assert!(x.viewer_actions.is_empty());
    }
}

/// A page from a file has no way to the web, not even to the site that Xiu shows, and none back into it.
#[test]
fn a_page_from_a_file_never_reads_the_web() {
    let tmp = Folder::new();
    let body = format!(
        "<link rel=stylesheet href='{HOME}a.css'><img src='{HOME}a.png'><p>File <a href='{HOME}'>go</a>"
    );
    let mut x = window(&tmp, &body, 1.);
    let (net, asked) = Net::of(|address, _, _| Ok(html(address, "")));
    x.html.loader.net = net;
    x.shell
        .as_mut()
        .unwrap()
        .restore_sites(Some("demo.example.org"));
    let request = x.html.source.as_ref().unwrap().lock().unwrap().reload();
    x.load_html(request);
    finish(&mut x);
    press(&mut x, "Tab");
    press(&mut x, "Enter");
    finish(&mut x);
    assert_eq!(x.html.link.as_deref(), Some(HOME), "it is asked about");
    assert!(texts(&x).contains("File"));
    assert!(addresses(&asked).is_empty());
}

/// A program in a tab cannot make Xiu ask a site: only somebody at the window can.
#[test]
fn a_program_opens_no_site() {
    let (mut x, asked) = opened(|address, _| Ok(html(address, "")));
    for local in [false, true] {
        x.tab_request(
            TabRequest::Open(HOME.into()),
            local,
            &tabs::Launchers::native(),
        );
        finish(&mut x);
        assert_eq!(addresses(&asked).len(), usize::from(local));
    }
}
