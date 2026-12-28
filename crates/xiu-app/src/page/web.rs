//! A page of a website that Xiu shows itself. It gets files from its own origin and from `data:`, and nothing else:
//! no file of this computer, no other server. What it names elsewhere is left out and counted. A load that fails ends
//! in a page of Xiu's own that says why.
use super::*;
use lhtml_resource::{Decision, PolicyResolver, ResourceError, ResourcePolicy, ResourceRequest};
use loading::{History, Request, check};
use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;
use xiu_fetch::{Caller, Error, Page, Progress, Stop};

/// The time for a page with all its files. A server that sends a byte now and then does not hold it for longer.
const LOAD_TIME: Duration = Duration::from_secs(120);
/// The most bytes of a page that are kept for the server's answer that they are still good.
const KEPT_BYTES: usize = 16 << 20;

/// What a press on a page of a failed load asks.
pub(crate) const AGAIN: &str = "web:again";
pub(crate) const BROWSER: &str = "web:browser";

type Fetch =
    dyn Fn(&xiu_fetch::Request<'_>, &Stop, &mut dyn Caller) -> Result<Page, Error> + Send + Sync;

/// The way to the web. A test puts its own in place of it, and has none without that.
#[derive(Clone)]
pub(crate) struct Net(Arc<Fetch>);

impl Default for Net {
    fn default() -> Self {
        Self(Arc::new(|request, stop, caller| {
            if cfg!(test) {
                return Err(Error::NoConnection);
            }
            xiu_fetch::fetch(request, stop, caller)
        }))
    }
}

/// The page as the server gave it, to ask later whether it is still good.
pub(crate) struct Kept {
    address: Url,
    etag: Option<String>,
    last_modified: Option<String>,
    media_type: String,
    bytes: Vec<u8>,
}

/// Where a page came from.
pub(super) struct Site {
    /// The address that the connection was made to, with the part of the page that is shown.
    pub(super) here: Url,
    kept: Option<Arc<Kept>>,
    left_out: usize,
}

/// What the window says of it.
pub(crate) struct Seen {
    pub address: String,
    /// The host that the connection was made to. The page has no say in it.
    pub host: String,
    pub left_out: usize,
}

pub(super) fn without_fragment(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

/// Whether a page of this origin may ask for the address: nothing else is asked for on its behalf.
fn is_of(url: &Url, origin: &url::Origin) -> bool {
    url.scheme() == "https"
        && url.origin() == *origin
        && url.username().is_empty()
        && url.password().is_none()
}

/// Names that a browser would save, not show. Their pages are not even asked for.
fn is_download(url: &Url) -> bool {
    const ENDINGS: [&str; 18] = [
        "7z", "apk", "appimage", "bz2", "deb", "dmg", "exe", "gz", "iso", "jar", "msi", "pdf",
        "rar", "rpm", "tar", "tgz", "xz", "zip",
    ];
    let name = url.path().rsplit('/').next().unwrap_or_default();
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    ending.is_some_and(|e| ENDINGS.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

impl Site {
    /// Whether a link leads to a page of the same site, which opens in the same tab.
    fn holds(&self, url: &Url) -> bool {
        is_of(url, &self.here.origin())
    }

    pub(super) fn seen(&self) -> Seen {
        Seen {
            address: self.here.to_string(),
            host: self.here.host_str().unwrap_or_default().to_owned(),
            left_out: self.left_out,
        }
    }

    pub(super) fn again(&self, origin: [f32; 2], back: History, forward: History) -> Request {
        let mut request = Request::web(self.here.clone(), origin, back, forward);
        request.kept = self.kept.clone();
        request
    }
}

/// Where a link of a web page leads.
pub(super) enum Link {
    /// To another part of this page.
    Part(Url),
    Page(Url),
    /// To a file of the site that a browser would save.
    Download(String),
    /// Somewhere that the browser may be asked for, if it is a web address at all.
    Elsewhere(String),
}

pub(super) fn link(site: &Site, base: &Url, href: &str, download: bool) -> Option<Link> {
    let href = href.trim();
    // A part of this page is one whatever `<base>` says.
    let base = if href.starts_with('#') {
        &site.here
    } else {
        base
    };
    let url = base.join(href).ok()?;
    let same = without_fragment(&url) == without_fragment(&site.here);
    Some(if same && url.fragment().is_some() {
        Link::Part(url)
    } else if site.holds(&url) && (download || is_download(&url)) {
        Link::Download(url.into())
    } else if site.holds(&url) {
        Link::Page(url)
    } else {
        Link::Elsewhere(url.into())
    })
}

/// What is said of an address that no browser is given.
pub(crate) const NOT_FOR_BROWSER: &str = "The address is too long to open it in the browser.";

/// The address as the browser is given it, if it is one for a browser. A URL lets a few signs stand in what is asked
/// of a site that no link may hold; a server takes them for the same when they are written with `%`.
pub(crate) fn for_browser(address: &str) -> Option<String> {
    let mut written = String::with_capacity(address.len());
    for c in address.chars() {
        match c {
            '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^' => {
                written.push_str(&format!("%{:02X}", c as u32));
            }
            c => written.push(c),
        }
    }
    match xiu_term::links::judge(&written, false, "") {
        xiu_term::links::LinkAction::Open(address) => Some(address),
        _ => None,
    }
}

/// The files that a page did not get because they are elsewhere, each once.
#[derive(Default)]
struct LeftOut {
    hasher: RandomState,
    known: RefCell<HashSet<u64>>,
}

impl LeftOut {
    fn add(&self, url: &Url) {
        let known = self.hasher.hash_one(url.as_str());
        self.known.borrow_mut().insert(known);
    }
}

/// Allows the page's own origin and `data:`, and counts what else is asked for.
struct Own<'a> {
    origin: url::Origin,
    left_out: &'a LeftOut,
}

impl ResourcePolicy for Own<'_> {
    fn decide(&self, request: &ResourceRequest) -> Decision {
        let url = &request.url;
        if url.scheme() == "data" || is_of(url, &self.origin) {
            return Decision::Allow;
        }
        self.left_out.add(url);
        Decision::Deny("not a file of this site".into())
    }
}

/// Ends the load when its time is over.
struct Clock<'a> {
    until: Instant,
    stop: &'a Stop,
}

impl Clock<'_> {
    fn over(&self) -> bool {
        Instant::now() >= self.until
    }
}

impl Caller for Clock<'_> {
    fn progress(&mut self, _: Progress) {
        if self.over() {
            self.stop.stop();
        }
    }
}

struct Files<'a> {
    net: &'a Net,
    stop: &'a Stop,
    until: Instant,
    cancel: &'a AtomicBool,
    left_out: LeftOut,
}

impl Files<'_> {
    fn get(&self, request: &xiu_fetch::Request<'_>) -> Result<Page, Error> {
        let mut clock = Clock {
            until: self.until,
            stop: self.stop,
        };
        if self.cancel.load(Ordering::Relaxed) || clock.over() {
            return Err(Error::Stopped);
        }
        (self.net.0)(request, self.stop, &mut clock)
    }
}

fn media_type(page: &Page) -> Option<String> {
    let essence = page.media_type.as_ref()?;
    Some(match &page.charset {
        Some(charset) => format!("{essence}; charset={charset}"),
        None => essence.clone(),
    })
}

impl ResourceResolver for Files<'_> {
    fn fetch(&self, request: &ResourceRequest) -> Result<Resource, ResourceError> {
        self.fetch_with_limit(request, lhtml_resource::MAX_FILE_BYTES)
    }

    fn fetch_with_limit(
        &self,
        request: &ResourceRequest,
        limit: u64,
    ) -> Result<Resource, ResourceError> {
        let url = request.url.clone();
        let asked = xiu_fetch::Request {
            address: url.as_str(),
            ..Default::default()
        };
        let page = match self.get(&asked) {
            Ok(page) => page,
            Err(why) => {
                if why == Error::LeftOrigin {
                    self.left_out.add(&url);
                }
                let reason = why.to_string();
                return Err(ResourceError::Unavailable { url, reason });
            }
        };
        if !(200..300).contains(&page.status) {
            return Err(ResourceError::NotFound { url });
        }
        let bytes_read = page.bytes.len() as u64;
        if bytes_read > limit {
            return Err(ResourceError::TooLarge {
                url,
                limit,
                bytes_read,
            });
        }
        Ok(Resource {
            media_type: media_type(&page),
            url: page.address,
            bytes: page.bytes,
        })
    }
}

/// The document itself with the part of it to show, or why there is none. A redirect may name the part.
fn document(
    address: &Url,
    kept: Option<Arc<Kept>>,
    files: &Files<'_>,
) -> Result<(Arc<Kept>, Option<String>), String> {
    if is_download(address) {
        return Err(
            "This is a file to download, not a page. Xiu saves no files from sites.".into(),
        );
    }
    let part = address.fragment().map(str::to_owned);
    let address = without_fragment(address);
    let kept = kept.filter(|kept| kept.address == address);
    let asked = xiu_fetch::Request {
        address: address.as_str(),
        etag: kept.as_ref().and_then(|kept| kept.etag.as_deref()),
        last_modified: kept.as_ref().and_then(|kept| kept.last_modified.as_deref()),
    };
    let page = files.get(&asked).map_err(|why| match why {
        Error::Stopped => "The site takes too long to send this page.".to_owned(),
        Error::LeftOrigin => {
            "The page leads to another site, and Xiu does not follow it there.".to_owned()
        }
        why => format!("Xiu could not load this page: {why}."),
    })?;
    match (page.status, kept) {
        (304, Some(kept)) => return Ok((kept, part)),
        (200..=299, _) => {}
        (401, _) => {
            return Err("The site asks for a sign-in here. Xiu does not sign in to sites.".into());
        }
        (404 | 410, _) => return Err("The site has no such page.".into()),
        (status, _) => return Err(format!("The site answered with the error {status}.")),
    }
    let shown = ["text/html", "application/xhtml+xml"];
    let essence = page.media_type.as_deref().unwrap_or("unknown");
    if !shown.contains(&essence) {
        return Err(format!(
            "This is a file to download ({essence}), not a page. Xiu saves no files from sites."
        ));
    }
    let part = page.address.fragment().map(str::to_owned).or(part);
    let kept = Kept {
        media_type: media_type(&page).unwrap_or_default(),
        address: without_fragment(&page.address),
        etag: page.etag,
        last_modified: page.last_modified,
        bytes: page.bytes,
    };
    Ok((Arc::new(kept), part))
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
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

/// The page of a failed load. What the server says stands in it as text alone.
fn failure(address: &Url, reason: &str) -> String {
    let shown: String = address.as_str().chars().take(300).collect();
    let (address, reason) = (escape(&shown), escape(reason));
    format!(
        "<!DOCTYPE html><title>Page not shown</title><style>
body{{margin:0;background:#f7f7f5;color:#1d1d1b;font-family:sans-serif;font-size:16px;line-height:24px}}
main{{max-width:560px;margin:0 auto;padding:72px 24px}}
h1{{font-size:24px;line-height:32px;margin:0 0 12px}}p{{margin:0 0 12px}}
.address{{color:#5b5b57;overflow-wrap:anywhere}}
button{{font-size:16px;padding:8px 16px;margin:12px 12px 0 0}}
</style><main><h1>This page is not shown</h1><p>{reason}</p><p class=address>{address}</p>
<button type=button autofocus {press}=\"{AGAIN}\">Try again</button>
<button type=button {press}=\"{BROWSER}\">Open in the browser</button></main>",
        press = own::PRESS,
    )
}

pub(super) fn open<T: TextSystem + GlyphRasterizer + Send>(
    mut request: Request,
    address: Url,
    make: fn() -> Engine<T>,
    font_file: FontFile<T>,
    cancel: &AtomicBool,
) -> Result<LocalPage<T>, String> {
    check(cancel)?;
    let (net, stop) = (request.net.clone(), request.stop.clone());
    let files = Files {
        net: &net,
        stop: &stop,
        until: Instant::now() + LOAD_TIME,
        cancel,
        left_out: LeftOut::default(),
    };
    // The fonts are looked through while the server answers.
    let (engine, got) = std::thread::scope(|scope| {
        let engine = scope.spawn(make);
        let got = document(&address, request.kept.take(), &files);
        (engine.join(), got)
    });
    let engine = engine.map_err(|_| PAGE_STOPPED.to_owned())?;
    check(cancel)?;
    let (back, forward) = (request.back.clone(), request.forward.clone());
    let (viewport, generation) = (request.viewport, request.generation);
    let (engine, reason, kept) = match got {
        Err(reason) => (engine, reason, None),
        Ok((kept, part)) => {
            match attempt(|| show(request, part, kept.clone(), engine, font_file, &files))
                .and_then(|page| page)
            {
                Ok(page) => return Ok(page),
                Err(why) => {
                    check(cancel)?;
                    (make(), format!("Xiu could not draw it. {why}"), Some(kept))
                }
            }
        }
    };
    let html = failure(&address, &reason);
    let mut page = LocalPage::write(&html, engine, font_file, viewport, generation)?;
    page.navigation.back = back;
    page.navigation.forward = forward;
    page.site = Some(Site {
        here: address,
        kept: kept.filter(is_worth_keeping),
        left_out: 0,
    });
    Ok(page)
}

fn is_worth_keeping(kept: &Arc<Kept>) -> bool {
    (kept.etag.is_some() || kept.last_modified.is_some()) && kept.bytes.len() <= KEPT_BYTES
}

fn show<T: TextSystem + GlyphRasterizer + Send>(
    request: Request,
    part: Option<String>,
    kept: Arc<Kept>,
    mut engine: Engine<T>,
    font_file: FontFile<T>,
    files: &Files<'_>,
) -> Result<LocalPage<T>, String> {
    let input = DocumentInput {
        bytes: kept.bytes.clone(),
        media_type: kept.media_type.clone(),
        base_url: kept.address.clone(),
    };
    let own = Own {
        origin: kept.address.origin(),
        left_out: &files.left_out,
    };
    let resolver = PolicyResolver::new(files, own);
    let session = engine
        .load(&input, request.viewport, &resolver)
        .map_err(|e| e.to_string())?;
    let left_out = files.left_out.known.borrow().len();
    let mut page = request.finish(session, part.as_deref(), engine, font_file, files.cancel)?;
    let mut here = kept.address.clone();
    here.set_fragment(part.as_deref());
    page.site = Some(Site {
        here,
        kept: Some(kept).filter(is_worth_keeping),
        left_out,
    });
    Ok(page)
}

#[cfg(test)]
pub(crate) mod tests;
