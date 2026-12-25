//! Exercise the binary's local resolver together with the page renderer.
#![cfg(feature = "page")]

#[path = "../src/page/files.rs"]
mod files;

use files::PageFiles;
use lhtml_engine::{DocumentSession, Engine, Viewport, display_list::DisplayItem};
use lhtml_resource::{
    Destination, MAX_FILE_BYTES, Resource, ResourceError, ResourceRequest, ResourceResolver,
};
use std::{
    cell::Cell,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Site(PathBuf);

impl Site {
    fn new(html: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "page-limits-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(dir.join("site")).unwrap();
        let site = Self(dir);
        fs::write(site.page(), html).unwrap();
        site
    }

    fn page(&self) -> PathBuf {
        self.0.join("site/index.html")
    }

    fn render(&self) -> DocumentSession {
        let (files, url, size) = PageFiles::open(&self.page()).unwrap();
        let (input, resolver) = files.document(url, size).unwrap();
        let session = Engine::with_fixed_font()
            .load(&input, Viewport::new(640., 480.), &resolver)
            .unwrap();
        assert!(
            session
                .rendered()
                .display_list
                .items
                .iter()
                .any(|item| matches!(item, DisplayItem::Text(run) if run.text == "Visible"))
        );
        session
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn growth_between_size_check_and_payload_read_is_refused() {
    use std::io::Write;
    let site = Site::new("<p>Visible</p>");
    let (files, url, size) = PageFiles::open(&site.page()).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(site.page())
        .unwrap()
        .write_all(b"!")
        .unwrap();
    assert_eq!(
        files.document(url, size).err().unwrap(),
        "the page grew while being read"
    );
    site.render();
}

#[test]
fn refused_path_is_not_reopened_by_another_initiator_or_query() {
    let site = Site::new("<p>Visible</p>");
    let (files, url, size) = PageFiles::open(&site.page()).unwrap();
    let (_, resolver) = files.document(url.clone(), size).unwrap();
    let css = site.page().with_file_name("local.css");
    fs::write(&css, "abcd").unwrap();
    let mut request = ResourceRequest::new(url.join("local.css").unwrap(), Destination::Style);
    assert!(matches!(
        resolver.fetch_with_limit(&request, 3),
        Err(ResourceError::TooLarge { bytes_read: 0, .. })
    ));
    fs::write(&css, "a").unwrap();
    request.initiator = Some(url.clone());
    request.url = url.join("local.css?v=2#again").unwrap();
    assert!(matches!(
        resolver.fetch(&request),
        Err(ResourceError::Denied { .. })
    ));
    let (files, url, size) = PageFiles::open(&site.page()).unwrap();
    assert_eq!(
        files
            .document(url, size)
            .unwrap()
            .1
            .fetch(&request)
            .unwrap()
            .bytes,
        b"a"
    );
}

#[test]
fn a_file_read_once_can_be_read_again_by_another_part_of_the_page() {
    let site = Site::new("<p>Visible</p>");
    let (files, url, size) = PageFiles::open(&site.page()).unwrap();
    let (_, resolver) = files.document(url.clone(), size).unwrap();
    fs::write(site.page().with_file_name("logo.png"), "logo").unwrap();
    let mut request = ResourceRequest::new(url.join("logo.png").unwrap(), Destination::Image);
    assert_eq!(resolver.fetch(&request).unwrap().bytes, b"logo");
    request.initiator = Some(url.join("style.css").unwrap());
    request.url = url.join("logo.png?v=2").unwrap();
    assert_eq!(resolver.fetch(&request).unwrap().bytes, b"logo");
}

// Model the provider's lookahead error without allocating hundreds of MiB.
// The final real file must be fetched with exactly the remaining allowance.
struct Meter<R> {
    inner: R,
    calls: Cell<u64>,
    last_limit: Cell<u64>,
}

impl<R: ResourceResolver> ResourceResolver for Meter<R> {
    fn fetch(&self, _: &ResourceRequest) -> Result<Resource, ResourceError> {
        panic!("unbounded request")
    }
    fn fetch_with_limit(
        &self,
        req: &ResourceRequest,
        limit: u64,
    ) -> Result<Resource, ResourceError> {
        let n = self.calls.get();
        self.calls.set(n + 1);
        self.last_limit.set(limit);
        if n < 3 {
            assert_eq!(limit, MAX_FILE_BYTES);
            return Err(ResourceError::TooLarge {
                url: req.url.clone(),
                limit,
                bytes_read: limit + 1,
            });
        }
        self.inner.fetch_with_limit(req, limit)
    }
}

#[test]
fn load_counts_document_and_failed_reads_only_once_across_layouts() {
    let site = Site::new("<p>Visible</p><img src=a><img src=b><img src=c><img src=d>");
    fs::write(site.page().with_file_name("d"), b"broken").unwrap();
    let (files, url, size) = PageFiles::open(&site.page()).unwrap();
    let (input, resolver) = files.document(url, size).unwrap();
    let meter = Meter {
        inner: resolver,
        calls: Cell::new(0),
        last_limit: Cell::new(0),
    };
    let mut engine = Engine::with_fixed_font();
    let mut session = engine
        .load(&input, Viewport::new(400., 300.), &meter)
        .unwrap();
    assert_eq!(MAX_FILE_BYTES, 64 << 20);
    assert_eq!(lhtml_engine::MAX_LOAD_BYTES, 256 << 20);
    // The addresses that the page names count as well.
    let addresses = (256 << 20) - size - 3 * (MAX_FILE_BYTES + 1) - meter.last_limit.get();
    assert!((1..1 << 16).contains(&addresses), "{addresses}");
    engine.set_viewport(&mut session, Viewport::new(500., 200.));
    engine.set_scroll(&mut session, 0., 32.);
    assert_eq!(meter.calls.get(), 4);
}

/// Counts what a page asks for and what it is given.
#[derive(Default)]
struct Told {
    asked: Cell<usize>,
    given: Cell<usize>,
}

struct Watched<'a, R>(R, &'a Told);

impl<R: ResourceResolver> ResourceResolver for Watched<'_, R> {
    fn fetch(&self, _: &ResourceRequest) -> Result<Resource, ResourceError> {
        panic!("unbounded request")
    }
    fn fetch_with_limit(
        &self,
        request: &ResourceRequest,
        limit: u64,
    ) -> Result<Resource, ResourceError> {
        let reply = self.0.fetch_with_limit(request, limit);
        self.1.asked.set(self.1.asked.get() + 1);
        self.1
            .given
            .set(self.1.given.get() + usize::from(reply.is_ok()));
        reply
    }
}

#[test]
fn no_part_of_a_page_reaches_the_network_or_leaves_the_folder() {
    // the part, and whether the engine loads such a thing at all
    let parts = [
        (
            "<style>@font-face {font-family:f; src:url(URL)} p {font-family:f}</style><p>Text",
            true,
        ),
        ("<style>p {background-image:url(URL)}</style><p>Text", true),
        ("<style>@import 'URL';</style>", true),
        ("<link rel=stylesheet href=URL>", true),
        ("<img src=URL>", true),
        ("<frameset><frame src=URL></frameset>", true),
        ("<object data=URL></object>", true),
        ("<embed src=URL>", true),
        ("<video poster=URL></video>", true),
        (
            "<svg width=9 height=9><image href=URL width=9 height=9 /></svg>",
            false,
        ),
        ("<iframe src=URL></iframe>", false),
        ("<script src=URL></script>", false),
    ];
    for (part, loads) in parts {
        for (url, inside) in [
            ("https://example.invalid/x.svg", false),
            ("//example.invalid/x.svg", false),
            ("../x.svg", false),
            ("x.svg", true),
        ] {
            let site = Site::new(&part.replace("URL", url));
            for file in ["x.svg", "site/x.svg"] {
                fs::write(
                    site.0.join(file),
                    "<svg xmlns='http://www.w3.org/2000/svg'/>",
                )
                .unwrap();
            }
            let (files, address, size) = PageFiles::open(&site.page()).unwrap();
            let (input, resolver) = files.document(address, size).unwrap();
            let told = Told::default();
            Engine::with_fixed_font()
                .load(&input, Viewport::new(640., 480.), &Watched(resolver, &told))
                .unwrap();
            assert_eq!(told.given.get() > 0, inside && loads, "{part} {url}");
            assert!(loads || told.asked.get() == 0, "{part} {url}");
        }
    }
}

#[test]
fn network_script_and_import_cycle_leave_local_content() {
    let site = Site::new(
        r#"<link rel=stylesheet href=a.css><p>Visible</p>
        <img src="https://example.invalid/no.png"><script src="https://example.invalid/no.js"></script>
        <script>document.body.appendChild(document.createElement('aside'))</script>"#,
    );
    fs::write(
        site.page().with_file_name("a.css"),
        "@import 'a.css'; p { color: red }",
    )
    .unwrap();
    let session = site.render();
    assert!(!session.document().dump().contains("<aside>"));
    let diag = &session.rendered().diagnostics;
    assert_eq!(diag.style_sheets, 1);
    assert_eq!(diag.missing.len(), 1);
    assert!(diag.missing[0].reason.contains("network"));
}

#[test]
fn parent_share_device_drive_and_links_cannot_load_outside_styles() {
    let site = Site::new("<p>Visible</p>");
    let outside = site.0.join("hide.css");
    fs::write(&outside, "p {display:none}").unwrap();
    let prefix = "\\".repeat(2);
    let share = format!(r"{prefix}host\share\hide.css");
    let device = format!(r"{prefix}.\NUL");
    let verbatim = format!(r"{prefix}?\UNC\host\share\hide.css");
    let drive = if site.page().to_string_lossy().starts_with(['Z', 'z']) {
        'Y'
    } else {
        'Z'
    };
    let other_drive = format!("{drive}:/hide.css");
    let mut refs = vec![
        "../hide.css",
        "%2e%2e/hide.css",
        &share,
        &device,
        &verbatim,
        &other_drive,
    ];
    let link = site.page().with_file_name("link.css");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&outside, link);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&outside, link);
    match linked {
        Ok(()) => refs.push("link.css"),
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(1314) => {
            eprintln!("symlinks require Windows developer mode")
        }
        Err(e) => panic!("{e}"),
    }
    for href in refs {
        fs::write(
            site.page(),
            format!("<link rel=stylesheet href='{href}'><p>Visible</p>"),
        )
        .unwrap();
        let session = site.render();
        assert_eq!(session.rendered().diagnostics.style_sheets, 0, "{href}");
        assert_eq!(session.rendered().diagnostics.missing.len(), 1, "{href}");
    }
}

#[test]
fn deep_page_is_bounded_and_can_relayout() {
    let site = Site::new(&format!("<p>Visible</p>{}end", "<div>".repeat(2048)));
    let mut session = site.render();
    assert!(session.box_tree().depth() <= 514);
    let mut engine = Engine::with_fixed_font();
    engine.set_viewport(&mut session, Viewport::new(320., 200.));
    session.rendered().display_list.validate().unwrap();
}
