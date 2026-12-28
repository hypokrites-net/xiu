use super::*;
use crate::page::input::Interactive;
use std::sync::Mutex;

/// What was asked for: the address, and the ETag that came with it.
pub(crate) type Asked = Arc<Mutex<Vec<(String, Option<String>)>>>;

impl Net {
    /// A web of the test's own, in memory.
    pub(crate) fn of(
        answer: impl Fn(&str, Option<&str>, &Stop) -> Result<Page, Error> + Send + Sync + 'static,
    ) -> (Self, Asked) {
        let asked = Asked::default();
        let notes = asked.clone();
        let net = Net(Arc::new(move |request, stop, _| {
            let etag = request.etag.map(str::to_owned);
            let note = (request.address.to_owned(), etag);
            notes.lock().unwrap().push(note);
            answer(request.address, request.etag, stop)
        }));
        (net, asked)
    }
}

pub(crate) fn answer(address: &str, status: u16, kind: &str, body: &str) -> Page {
    Page {
        address: Url::parse(address).unwrap(),
        status,
        media_type: Some(kind.into()),
        charset: Some("utf-8".into()),
        etag: None,
        last_modified: None,
        bytes: body.as_bytes().to_vec(),
    }
}

pub(crate) fn html(address: &str, body: &str) -> Page {
    answer(address, 200, "text/html", body)
}

pub(crate) fn addresses(asked: &Asked) -> Vec<String> {
    let asked = asked.lock().unwrap();
    asked.iter().map(|(address, _)| address.clone()).collect()
}

const HOME: &str = "https://demo.example.org/";

fn load(
    net: Net,
    address: &str,
) -> Result<LocalPage<impl TextSystem + GlyphRasterizer + Send>, String> {
    let mut request = Request::site(Url::parse(address).unwrap());
    request.net = net;
    let url = request.address().unwrap().clone();
    open(
        request,
        url,
        Engine::with_fixed_font,
        |_, _| None,
        &AtomicBool::new(false),
    )
}

/// A page names whatever it wants in every way that it has. Only its own server is asked, once for each file.
#[test]
fn a_page_gets_files_from_its_own_origin_alone() {
    let own = std::env::temp_dir().join("secret.png");
    let file = Url::from_file_path(own).unwrap();
    let elsewhere = [
        file.as_str(),
        "http://demo.example.org/plain.png",
        "https://demo.example.org:8443/port.png",
        "https://ada:word@demo.example.org/user.png",
        "https://demo.example.org.evil.test/longer.png",
        "https://evil.test/a.png",
        "//evil.test/b.png",
    ];
    let mut body = String::from(
        "<link rel=stylesheet href=own.css><link rel=stylesheet href='https://evil.test/a.css'>\
        <link rel=stylesheet href='data:text/css,p{color:red}'><p>Words</p><img src=own.png>\
        <iframe src='https://evil.test/frame.html'></iframe>",
    );
    for url in elsewhere {
        body.push_str(&format!("<img src='{url}'><img src='{url}'>"));
    }
    let (net, asked) = Net::of(move |address, _, _| {
        Ok(match address {
            HOME => html(HOME, &body),
            "https://demo.example.org/own.css" => answer(
                address,
                200,
                "text/css",
                "@import 'https://evil.test/b.css';\
                @font-face{font-family:f;src:url(https://evil.test/f.woff2)}p{font-family:f;\
                background:url(https://evil.test/bg.png)}",
            ),
            _ => answer(address, 404, "text/plain", ""),
        })
    });
    let page = load(net, HOME).unwrap();
    let asked = addresses(&asked);
    for address in &asked {
        let url = Url::parse(address).unwrap();
        assert!(
            address.starts_with(HOME) && url.username().is_empty(),
            "{address}"
        );
    }
    assert!(asked.contains(&format!("{HOME}own.css")), "its own style");
    assert!(asked.contains(&format!("{HOME}own.png")), "its own picture");
    let left_out = page.site().unwrap().left_out;
    assert!(left_out > elsewhere.len(), "each place once: {left_out}");
    assert!(
        left_out < 2 * elsewhere.len(),
        "each place once: {left_out}"
    );
}

/// A file of the site that leads to another one is as much left out as one that is named there.
#[test]
fn a_file_that_leads_elsewhere_is_counted() {
    let (net, _) = Net::of(|address, _, _| match address {
        HOME => Ok(html(HOME, "<img src=a.png><img src=b.png>")),
        "https://demo.example.org/a.png" => Err(Error::LeftOrigin),
        _ => Err(Error::NoConnection),
    });
    let page = load(net, HOME).unwrap();
    assert_eq!(page.site().unwrap().left_out, 1);
}

/// Signs that a link may not hold are written so that the browser gets the same address.
#[test]
fn the_browser_gets_an_address_that_it_may_have() {
    let given = for_browser("https://a.test/x?a={1}|b^`").unwrap();
    assert_eq!(given, "https://a.test/x?a=%7B1%7D%7Cb%5E%60");
    assert_eq!(for_browser("file:///C:/a"), None);
    assert_eq!(for_browser("https://ada@a.test/"), None);
    assert_eq!(
        for_browser(&format!("https://a.test/{}", "a".repeat(2048))),
        None
    );
}

/// `<base>` moves what a page's names mean, not what the page may have.
#[test]
fn a_base_element_does_not_move_the_origin() {
    // The engine takes no `file:` for a base, so the name means a file of the site.
    for (base, own) in [
        ("https://evil.test/", None),
        ("file:///C:/", Some("a.png")),
        ("/deep/", Some("deep/a.png")),
    ] {
        let body = format!("<base href='{base}'><img src=a.png>");
        let (net, asked) = Net::of(move |address, _, _| match address {
            HOME => Ok(html(HOME, &body)),
            _ => Err(Error::NoConnection),
        });
        let page = load(net, HOME).unwrap();
        let left_out = usize::from(own.is_none());
        assert_eq!(page.site().unwrap().left_out, left_out, "{base}");
        let there = own.map(|name| format!("{HOME}{name}"));
        assert_eq!(addresses(&asked).get(1), there.as_ref(), "{base}");
    }
}

/// The address of a page says where it is, so a link is judged by that.
#[test]
fn a_link_is_of_the_site_only_by_its_whole_origin() {
    let url = |text: &str| Url::parse(text).unwrap();
    let site = Site {
        here: url("https://demo.example.org/a/b.html?q#top"),
        kept: None,
        left_out: 0,
    };
    let of = |base: &str, href: &str, saved: bool| match link(&site, &url(base), href, saved) {
        Some(Link::Part(url)) => format!("part {url}"),
        Some(Link::Page(url)) => format!("page {url}"),
        Some(Link::Download(url)) => format!("download {url}"),
        Some(Link::Elsewhere(url)) => format!("elsewhere {url}"),
        None => "nothing".into(),
    };
    let here = "https://demo.example.org/a/b.html?q";
    for (href, want) in [
        ("#one", "part https://demo.example.org/a/b.html?q#one"),
        ("c.html#x", "page https://demo.example.org/a/c.html#x"),
        ("/", "page https://demo.example.org/"),
        ("f.ZIP", "download https://demo.example.org/a/f.ZIP"),
        (
            "http://demo.example.org/",
            "elsewhere http://demo.example.org/",
        ),
        (
            "https://demo.example.org:444/",
            "elsewhere https://demo.example.org:444/",
        ),
        (
            "https://a@demo.example.org/",
            "elsewhere https://a@demo.example.org/",
        ),
        (
            "https://demo.example.org@evil.test/",
            "elsewhere https://demo.example.org@evil.test/",
        ),
        ("file:///etc/passwd", "elsewhere file:///etc/passwd"),
        ("https://", "nothing"),
    ] {
        assert_eq!(of(here, href, false), want);
    }
    assert!(of(here, "c.html", true).starts_with("download"));
    let moved = "https://evil.test/";
    assert_eq!(
        of(moved, "c.html", false),
        "elsewhere https://evil.test/c.html"
    );
    assert!(of(moved, "#one", false).starts_with("part https://demo.example.org/"));
}

/// A server that never ends does not hold the page: its files are left, and the document has its reason.
#[test]
fn a_load_has_an_end() {
    let (net, asked) = Net::of(|address, _, _| Ok(html(address, "")));
    let stop = Stop::new();
    let over = Files {
        net: &net,
        stop: &stop,
        until: Instant::now(),
        cancel: &AtomicBool::new(false),
        left_out: LeftOut::default(),
    };
    let url = Url::parse(HOME).unwrap();
    let why = document(&url, None, &over).err().unwrap();
    assert!(why.contains("too long"), "{why}");
    assert!(addresses(&asked).is_empty(), "nothing more is asked for");
    // One that is on its way is broken off.
    let mut clock = Clock {
        until: Instant::now(),
        stop: &stop,
    };
    clock.progress(Progress {
        received: 1,
        total: None,
    });
    assert!(stop.is_stopped());
}

/// What the server or an address says is text on the page of a failure, and no part of it.
#[test]
fn the_page_of_a_failure_takes_no_markup() {
    let address = "https://demo.example.org/?<img src=x>&\"'";
    let (net, _) = Net::of(|address, _, _| Ok(answer(address, 200, "a/<b>\"&'", "")));
    let page = load(net, address).unwrap();
    assert!(page.own() && page.site().is_some());
    let shown = failure(&Url::parse(HOME).unwrap(), "<script>'\"&");
    assert!(shown.contains("&lt;script&gt;&#39;&quot;&amp;"));
    let doc = page.session.document();
    let elements = (0..doc.len()).filter_map(|i| doc.node_id(i));
    let made = elements.filter(|&n| doc.is_html_element(n, "img") || doc.is_html_element(n, "b"));
    assert_eq!(made.count(), 0);
}

/// A page of 2.5 MB with 24 slides, or one that somebody saved.
fn large_page(css: [f32; 2], scale: f32) -> LocalPage<CosmicTextSystem> {
    let mut body = String::from(
        "<!DOCTYPE html><title>Slides</title><style>body{margin:0;font:16px/24px sans-serif}\
        section{min-height:900px;padding:40px;border-bottom:1px solid #888}\
        .c{display:inline-block;width:220px;margin:8px;padding:12px;border-radius:8px;background:#eef}\
        </style>",
    );
    // Most of the bytes of such a page are pictures inside it. Here they are bytes that no decoder takes.
    let filler = "A".repeat(100_000);
    for slide in 0..24 {
        body.push_str(&format!("<section id=s{slide}><h1>Slide {slide}</h1>"));
        for card in 0..18 {
            body.push_str(&format!(
                "<div class=c><h3>Card {card}</h3><p>Some words that go over a few lines, as on a page.</p></div>"
            ));
        }
        body.push_str(&format!(
            "<img alt='' src='data:image/png;base64,{filler}'></section>"
        ));
    }
    if let Ok(path) = std::env::var("XIU_MEASURE_PAGE") {
        body = std::fs::read_to_string(path).unwrap();
    }
    let (net, _) = Net::of(move |address, _, _| Ok(html(address, &body)));
    let mut request = Request::site(Url::parse(HOME).unwrap());
    request.net = net;
    let url = request.address().unwrap().clone();
    request.viewport = viewport(css[0], css[1], scale);
    let make = Engine::with_system_fonts;
    let file = CosmicTextSystem::font_file;
    let page = open(request, url, make, file, &AtomicBool::new(false)).unwrap();
    assert!(!page.own(), "a failure is no page");
    page
}

const SCREENS: [([u32; 2], f32); 2] = [([1920, 1080], 1.), ([3840, 2160], 2.)];
pub(crate) const SCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

pub(crate) fn screen(device: &wgpu::Device, [width, height]: [u32; 2]) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SCREEN_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// `cargo test --release -p xiu-app --bin liminal-xiu --locked --offline -- --ignored --nocapture the_time_of_a_large`
/// The time to the first picture, and 300 frames of scrolling through the page, twice, at two sizes.
#[test]
#[ignore = "a measurement"]
fn the_time_of_a_large_page() {
    use xiu_draw::{GlyphCache, headless_device};
    let gpu = headless_device().expect("a graphics adapter");
    let (device, queue) = (&gpu.device, &gpu.queue);
    for (size, scale) in SCREENS {
        let started = Instant::now();
        let css = size.map(|side| side as f32 / scale);
        let page = Arc::new(Mutex::new(large_page(css, scale)));
        let mut shown = xiu_render::page::Page::shared(page.clone(), 0., device, queue);
        let mut cache = GlyphCache::for_renderer(device, queue);
        let view = screen(device, size).create_view(&Default::default());
        // What the window draws for a frame, up to the end of the work of the graphics card, in its parts.
        let mut draw = || {
            let start = Instant::now();
            cache.begin_frame();
            let (size, room) = ((size[0], size[1]), (0, 0));
            let report = shown
                .draw(
                    device,
                    queue,
                    &mut cache,
                    &view,
                    SCREEN_FORMAT,
                    size,
                    room,
                    scale,
                    false,
                )
                .unwrap();
            let sent = start.elapsed();
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let s = report.spent;
            let known = s.check + s.pin + s.prepare + s.pictures + s.encode;
            let parts = [
                s.check,
                s.pin,
                s.prepare,
                s.pictures,
                s.encode,
                sent - known,
                start.elapsed() - sent,
            ];
            (parts, report)
        };
        let loaded = started.elapsed();
        let first = draw().0;
        println!(
            "\n{size:?} at {scale}: loaded {loaded:?}, first picture {:?} in {first:.1?}",
            started.elapsed()
        );
        let end = {
            let mut page = page.lock().unwrap();
            let list = page.parts().0;
            println!("{} items, {} pictures", list.items.len(), list.images.len());
            list.size.height - css[1]
        };
        // The second time everything has been seen once.
        for round in ["first", "second"] {
            page.lock().unwrap().pan([0., 0.]);
            let mut most = [0; 5];
            let mut frames: Vec<_> = (0..300)
                .map(|frame| {
                    let start = Instant::now();
                    let to = [0., end * frame as f32 / 299.];
                    page.lock().unwrap().pan(to);
                    let (parts, report) = draw();
                    let time = start.elapsed();
                    let counts = [
                        report.draws,
                        report.passes,
                        report.batches,
                        report.layers,
                        report.atlas_misses,
                    ];
                    for (most, count) in most.iter_mut().zip(counts) {
                        *most = count.max(*most);
                    }
                    (time, frame, parts)
                })
                .collect();
            print!("{round}: ");
            let names = [
                "check", "pin", "walk", "pictures", "record", "submit", "card",
            ];
            for (i, name) in names.into_iter().enumerate() {
                let mut part: Vec<_> = frames.iter().map(|f| f.2[i]).collect();
                part.sort();
                print!("{name} {:.1?}/{:.1?}, ", part[150], part[297]);
            }
            frames.sort();
            println!(
                "\n  whole: median {:.1?}, 99th {:.1?}, slowest {:.1?} at frame {}; most draws, passes, batches, layers, \
                new glyphs {most:?}",
                frames[150].0, frames[297].0, frames[299].0, frames[299].1
            );
            for (time, frame, parts) in &frames[294..] {
                println!("  {frame}: {time:.1?} {parts:.1?}");
            }
        }
    }
}

pub(crate) fn pixels(gpu: &xiu_draw::HeadlessDevice, from: &wgpu::Texture) -> Vec<u8> {
    let (device, queue) = (&gpu.device, &gpu.queue);
    let row = from.width() * 4;
    assert_eq!(row % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT, 0);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * from.height()),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        from.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        from.size(),
    );
    queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |done| done.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    buffer.get_mapped_range(..).unwrap().to_vec()
}

/// What makes a page fast may not change it: at 40 places it is, to the pixel, what it is when all of it is looked at.
#[test]
#[ignore = "with a saved page"]
fn a_large_page_is_the_same_picture() {
    use xiu_draw::{Drawer, GlyphCache, Target, headless_device};
    let gpu = headless_device().expect("a graphics adapter");
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut all = std::hash::DefaultHasher::new();
    for (size, scale) in SCREENS {
        let css = size.map(|side| side as f32 / scale);
        let page = Arc::new(Mutex::new(large_page(css, scale)));
        let mut shown = xiu_render::page::Page::shared(page.clone(), 0., device, queue);
        let mut plain = Drawer::new(device, queue);
        let mut caches = [(); 2].map(|()| GlyphCache::for_renderer(device, queue));
        let targets = [(); 2].map(|()| screen(device, size));
        let views = targets
            .each_ref()
            .map(|t| t.create_view(&Default::default()));
        for place in 0..40 {
            for cache in &mut caches {
                cache.begin_frame();
            }
            let mut held = page.lock().unwrap();
            let end = held.document_size()[1] - css[1];
            // Places between the pixels, too.
            held.pan([0., end * place as f32 / 39.]);
            drop(held);
            let (whole, room) = ((size[0], size[1]), (0, 0));
            shown
                .draw(
                    device,
                    queue,
                    &mut caches[0],
                    &views[0],
                    SCREEN_FORMAT,
                    whole,
                    room,
                    scale,
                    false,
                )
                .unwrap();
            let mut held = page.lock().unwrap();
            let origin = held.origin().unwrap();
            let (list, fonts, images) = held.parts();
            let mut encoder = device.create_command_encoder(&Default::default());
            let into = Target {
                encoder: &mut encoder,
                view: &views[1],
                format: SCREEN_FORMAT,
                size,
                rect: Some([0, 0, size[0], size[1]]),
                origin,
                underlay: Some(lhtml_engine::display_list::Color::WHITE),
            };
            plain
                .draw(list, scale, &mut caches[1], fonts, images, into)
                .unwrap();
            queue.submit([encoder.finish()]);
            let [fast, slow] = targets.each_ref().map(|t| pixels(&gpu, t));
            let apart = fast.iter().zip(&slow).filter(|(a, b)| a != b).count();
            assert_eq!(apart, 0, "{size:?} at {origin:?}");
            std::hash::Hash::hash(&fast, &mut all);
        }
    }
    // For a comparison with another version of the drawer.
    println!("all pictures: {:x}", std::hash::Hasher::finish(&all));
}

/// A snapshot is made without a window that could ask, so it fetches from no site. If it took any address, a script that names a page could send Xiu anywhere.
#[test]
fn a_snapshot_asks_no_site() {
    for address in [
        "https://example.org/",
        "https://demo.example.org/page.html",
        "https://ada@example.org/",
    ] {
        let why = crate::page::load(std::path::Path::new(address)).err();
        assert_eq!(
            why.as_deref(),
            Some("a snapshot shows no page of the web"),
            "{address}"
        );
    }
}
