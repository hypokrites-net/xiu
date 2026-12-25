//! Resources for the page renderer: what the engine asks for beyond the document it was handed
//! (style sheets, images, fonts), who answers, and the policy that decides first.
//!
//! # What this crate owns
//!
//! - The request and its answer ([`ResourceRequest`], [`Resource`], [`ResourceError`]) and
//!   the resolver interface ([`ResourceResolver`]): the engine's only way out.
//! - The policy hook ([`ResourcePolicy`]) and [`PolicyResolver`], which asks the policy
//!   before anything is fetched. The default policy, [`LocalOnly`], denies the network:
//!   a document reaches nothing over the network unless its embedder chooses a policy that
//!   allows it. That includes `file:` URLs with a host, which Windows opens as network
//!   shares or devices ([`is_local_file_url`]).
//! - The first providers: [`LocalFileProvider`] (`file:` URLs inside one folder and never
//!   outside it, checked by their text before the disk is touched; not on wasm32),
//!   [`MemoryResolver`] (resources held in memory: tests, pages bundled with an app) and `data:`
//!   URLs ([`decode_data_url`]).
//! - Media types for file extensions ([`media_type_for_extension`]).
//!
//! # What it must not do
//!
//! - Open network connections: no provider here does. One would come behind the same trait, allowed
//!   by a policy the embedder picks.
//! - Parse, decode or cache what it fetches: the engine and `lhtml-image` do.
//! - Start processes or listen on ports.

// One module may hold unsafe code: the Windows walk below the provider's folder
// (`folder::nt`, NtCreateFile relative to a handle), which no safe interface offers.
#![deny(unsafe_code)]

use std::collections::HashMap;
use std::fmt;

use url::Url;

#[cfg(not(target_arch = "wasm32"))]
mod folder;

/// Maximum bytes of a document or supplied subresource.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Resolve an authored reference before URL normalization can erase a parent segment
/// or turn an absolute filesystem path into an apparently valid in-root file URL.
pub fn resolve_reference(base: &Url, reference: &str) -> Result<Url, String> {
    let reference = reference.trim();
    let url = base.join(reference).map_err(|e| e.to_string())?;
    if is_local_file_url(&url) || (base.scheme() == "file" && (url.scheme().len() == 1 || reference.starts_with('\\')))
    {
        let path = reference.split(['?', '#']).next().unwrap_or("");
        let decoded: Vec<_> = percent_bytes(path).collect();
        let path = String::from_utf8_lossy(&decoded);
        if path.starts_with(['/', '\\'])
            || path.contains(['\\', '\n', '\r', '\t'])
            || path.split('/').any(|part| part == ".." || part.contains(':'))
        {
            return Err(format!(
                "{url}: denied: local references must be relative and inside the folder"
            ));
        }
    }
    Ok(url)
}

/// What a resource is for (a subset of the Fetch standard's request destinations).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Destination {
    Document,
    Style,
    Image,
    Font,
    Other,
}

/// A request for a resource.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResourceRequest {
    pub url: Url,
    pub destination: Destination,
    /// The URL of the document (or style sheet) that asked.
    pub initiator: Option<Url>,
}

impl ResourceRequest {
    pub fn new(url: Url, destination: Destination) -> ResourceRequest {
        ResourceRequest {
            url,
            destination,
            initiator: None,
        }
    }
}

/// A fetched resource.
#[derive(Clone, PartialEq, Eq)]
pub struct Resource {
    /// The URL it came from.
    pub url: Url,
    /// Its media type as the provider knows it (a file's extension, a `data:` URL's type).
    pub media_type: Option<String>,
    pub bytes: Vec<u8>,
}

impl fmt::Debug for Resource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resource")
            .field("url", &self.url.as_str())
            .field("media_type", &self.media_type)
            .field("bytes", &format_args!("{} bytes", self.bytes.len()))
            .finish()
    }
}

/// Why a resource was not fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceError {
    /// The policy refused it.
    Denied {
        url: Url,
        reason: String,
    },
    /// No provider here serves the URL's scheme.
    Unsupported {
        url: Url,
    },
    NotFound {
        url: Url,
    },
    /// Bigger than the provider's limit, in bytes.
    TooLarge {
        url: Url,
        limit: u64,
        /// Payload bytes read or decoded, including the lookahead byte on overflow.
        bytes_read: u64,
    },
    /// The provider could not read it.
    Unavailable {
        url: Url,
        reason: String,
    },
}

impl ResourceError {
    pub fn url(&self) -> &Url {
        match self {
            ResourceError::Denied { url, .. }
            | ResourceError::Unsupported { url }
            | ResourceError::NotFound { url }
            | ResourceError::TooLarge { url, .. }
            | ResourceError::Unavailable { url, .. } => url,
        }
    }
}

impl fmt::Display for ResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResourceError::Denied { url, reason } => write!(f, "{url}: denied: {reason}"),
            ResourceError::Unsupported { url } => write!(f, "{url}: no provider for {}: URLs", url.scheme()),
            ResourceError::NotFound { url } => write!(f, "{url}: not found"),
            ResourceError::TooLarge { url, limit, .. } => write!(f, "{url}: larger than {limit} bytes"),
            ResourceError::Unavailable { url, reason } => write!(f, "{url}: {reason}"),
        }
    }
}

impl std::error::Error for ResourceError {}

/// What fetches resources.
pub trait ResourceResolver {
    fn fetch(&self, request: &ResourceRequest) -> Result<Resource, ResourceError>;

    /// Remaining decoded bytes for this reply. Streaming providers can enforce the limit
    /// during retrieval. The load also checks every returned resource.
    fn fetch_with_limit(&self, request: &ResourceRequest, _limit: u64) -> Result<Resource, ResourceError> {
        self.fetch(request)
    }
}

impl<R: ResourceResolver + ?Sized> ResourceResolver for &R {
    fn fetch(&self, request: &ResourceRequest) -> Result<Resource, ResourceError> {
        (**self).fetch(request)
    }

    fn fetch_with_limit(&self, request: &ResourceRequest, limit: u64) -> Result<Resource, ResourceError> {
        (**self).fetch_with_limit(request, limit)
    }
}

impl<R: ResourceResolver + ?Sized> ResourceResolver for Box<R> {
    fn fetch(&self, request: &ResourceRequest) -> Result<Resource, ResourceError> {
        (**self).fetch(request)
    }

    fn fetch_with_limit(&self, request: &ResourceRequest, limit: u64) -> Result<Resource, ResourceError> {
        (**self).fetch_with_limit(request, limit)
    }
}

/// A policy's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny(String),
}

/// The hook that decides, before anything is fetched, whether a request may go out.
pub trait ResourcePolicy {
    fn decide(&self, request: &ResourceRequest) -> Decision;
}

/// The default policy: no network. `data:` URLs are allowed, and `file:` URLs that name this
/// machine (a file provider still keeps to its own folder); every other URL is denied.
///
/// A `file:` URL with a host (`file://server/share/x.png`, which a `file:` page's
/// `//server/share/x.png` resolves to) names another machine: Windows would open it as an SMB
/// or WebDAV share and offer the user's credentials, `file://./pipe/name` is a named pipe, and
/// `file://127.0.0.1/c$/` an administrative share. So every host but `localhost` (which the
/// URL parser empties anyway) is denied here, whatever provider sits behind the policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalOnly;

/// Whether a URL is a `file:` URL naming this machine: no host, an empty one, or `localhost`.
pub fn is_local_file_url(url: &Url) -> bool {
    url.scheme() == "file"
        && url
            .host_str()
            .is_none_or(|h| h.is_empty() || h.eq_ignore_ascii_case("localhost"))
}

impl ResourcePolicy for LocalOnly {
    fn decide(&self, request: &ResourceRequest) -> Decision {
        match request.url.scheme() {
            "data" => Decision::Allow,
            "file" if is_local_file_url(&request.url) => Decision::Allow,
            "file" => Decision::Deny(format!(
                "file://{}/ names another machine (a network share or a device), which is off for this document",
                request.url.host_str().unwrap_or_default()
            )),
            scheme => Decision::Deny(format!(
                "{scheme}: URLs go over the network, which is off for this document"
            )),
        }
    }
}

/// A resolver behind a policy: the policy decides first, `data:` URLs are decoded here, and
/// everything else goes to the resolver inside.
#[derive(Clone, Debug)]
pub struct PolicyResolver<R, P = LocalOnly> {
    resolver: R,
    policy: P,
}

impl<R: ResourceResolver> PolicyResolver<R, LocalOnly> {
    /// The resolver with the network denied.
    pub fn local_only(resolver: R) -> PolicyResolver<R, LocalOnly> {
        PolicyResolver {
            resolver,
            policy: LocalOnly,
        }
    }
}

impl<R: ResourceResolver, P: ResourcePolicy> PolicyResolver<R, P> {
    pub fn new(resolver: R, policy: P) -> PolicyResolver<R, P> {
        PolicyResolver { resolver, policy }
    }

    pub fn policy(&self) -> &P {
        &self.policy
    }
}

impl<R: ResourceResolver, P: ResourcePolicy> ResourceResolver for PolicyResolver<R, P> {
    fn fetch(&self, request: &ResourceRequest) -> Result<Resource, ResourceError> {
        self.fetch_with_limit(request, MAX_FILE_BYTES)
    }

    fn fetch_with_limit(&self, request: &ResourceRequest, limit: u64) -> Result<Resource, ResourceError> {
        if let Decision::Deny(reason) = self.policy.decide(request) {
            return Err(ResourceError::Denied {
                url: request.url.clone(),
                reason,
            });
        }
        if request.url.scheme() == "data" {
            return decode_data_url_limited(&request.url, limit);
        }
        self.resolver.fetch_with_limit(request, limit)
    }
}

/// Resources held in memory, by URL (fragments ignored).
#[derive(Clone, Debug, Default)]
pub struct MemoryResolver {
    entries: HashMap<String, (Option<String>, Vec<u8>)>,
}

fn without_fragment(url: &Url) -> String {
    let mut url = url.clone();
    url.set_fragment(None);
    url.into()
}

impl MemoryResolver {
    pub fn new() -> MemoryResolver {
        MemoryResolver::default()
    }

    pub fn insert(&mut self, url: &Url, media_type: Option<&str>, bytes: impl Into<Vec<u8>>) {
        self.entries
            .insert(without_fragment(url), (media_type.map(str::to_string), bytes.into()));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl ResourceResolver for MemoryResolver {
    fn fetch(&self, request: &ResourceRequest) -> Result<Resource, ResourceError> {
        let (media_type, bytes) =
            self.entries
                .get(&without_fragment(&request.url))
                .ok_or_else(|| ResourceError::NotFound {
                    url: request.url.clone(),
                })?;
        Ok(Resource {
            url: request.url.clone(),
            media_type: media_type.clone(),
            bytes: bytes.clone(),
        })
    }
}

/// `file:` URLs inside one folder, and nothing else. Not on wasm32, which has no files.
///
/// A request is checked by its URL and its path's text before anything on disk is touched
/// ([`check_local_path`]): a URL with a host; a network (`\\server\share`), verbatim (`\\?\`)
/// or device (`\\.\`) path; a name Windows keeps for a device (`CON`, `NUL`, `COM1`, ...); an
/// alternate data stream (`name:stream`); a `..` segment (from an encoded separator); or a
/// path that does not start with the folder's own: each is denied without a file-system call.
/// Only then is the disk touched: each name is opened below the handle of the folder before it,
/// from the provider's folder down, never by a path from the top, so a folder renamed or made a
/// link meanwhile cannot redirect the walk. A link met on the way is resolved as text inside the
/// folder and the walk starts again from it (at most 32 links); a link that leads out is denied
/// without touching its target. A path outside the folder is denied whether or not it exists,
/// so a document cannot learn which files exist elsewhere.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct LocalFileProvider {
    /// The folder as the file system names it (canonical, on Windows with `\\?\`): a file's
    /// own resolved path must start with it.
    root: std::path::PathBuf,
    /// The same folder as a `file:` URL's path spells it (on Windows a drive path, without
    /// the `\\?\`): a request's path must start with it before the disk is touched.
    root_text: std::path::PathBuf,
    /// The folder, held open from `new` on: every open starts at this handle, never at a
    /// path.
    directory: std::sync::Arc<std::fs::File>,
    max_bytes: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl LocalFileProvider {
    /// The default size limit: 64 MiB per file.
    pub const DEFAULT_MAX_BYTES: u64 = MAX_FILE_BYTES;

    /// A provider for the files inside `root`, which must exist on one of this machine's
    /// drives (a folder on a network share is refused: what it holds is another machine's).
    pub fn new(root: impl AsRef<std::path::Path>) -> std::io::Result<LocalFileProvider> {
        let root = root.as_ref().canonicalize()?;
        let root_text = local_paths::plain_root(&root).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{}: not a folder on this machine's drives", root.display()),
            )
        })?;
        if !root.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "root must be a folder",
            ));
        }
        Ok(LocalFileProvider {
            directory: std::sync::Arc::new(folder::open_root(&root)?),
            root,
            root_text,
            max_bytes: Self::DEFAULT_MAX_BYTES,
        })
    }

    /// A lower size limit per file; it cannot be raised above [`MAX_FILE_BYTES`].
    pub fn with_max_bytes(mut self, max_bytes: u64) -> LocalFileProvider {
        self.max_bytes = max_bytes.min(MAX_FILE_BYTES);
        self
    }

    /// The size limit per file.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// The folder, as the file system names it.
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// Open an authored path relative to the provider's root. The resolver trait takes
    /// already-resolved URLs. Use this entry point when the caller has a path string.
    pub fn fetch_relative(&self, reference: &str, destination: Destination) -> Result<Resource, ResourceError> {
        // a folder whose name is not Unicode has no `file:` URL
        let base = Url::from_directory_path(&self.root_text).map_err(|()| ResourceError::Denied {
            url: Url::parse("file:///").expect("a constant URL"),
            reason: "the folder's name has no file: URL".to_string(),
        })?;
        let url = resolve_reference(&base, reference).map_err(|reason| ResourceError::Denied {
            url: base.clone(),
            reason,
        })?;
        self.fetch(&ResourceRequest::new(url, destination))
    }

    /// The path a request names, checked by its text alone: a `file:` URL for this machine,
    /// a plain local path ([`check_local_path`]) inside the folder. Nothing on disk is
    /// touched.
    pub fn path_for(&self, url: &Url) -> Result<std::path::PathBuf, String> {
        if url.scheme() != "file" {
            return Err(format!("{}: URLs are not files", url.scheme()));
        }
        if !is_local_file_url(url) {
            return Err("it names another machine (a network share or a device)".to_string());
        }
        let path = url
            .to_file_path()
            .map_err(|_| "not a path on this machine".to_string())?;
        check_local_path(&path)?;
        if !local_paths::starts_with_text(&path, &self.root_text) {
            return Err("outside the folder this document may read".to_string());
        }
        Ok(path)
    }
}

/// Checks a path by its text alone, touching nothing on disk: it must be absolute and plain,
/// on this machine (on Windows a drive letter and its root; never a network, verbatim or device
/// path), every segment after the root a name (no `..`), and no name one that Windows keeps for
/// a device, a stream or a wildcard.
#[cfg(not(target_arch = "wasm32"))]
pub fn check_local_path(path: &std::path::Path) -> Result<(), String> {
    local_paths::check_plain(path).map_err(str::to_string)
}

#[cfg(not(target_arch = "wasm32"))]
mod local_paths {
    use std::ffi::OsStr;
    use std::path::{Component, Path, PathBuf, Prefix};

    /// See [`super::check_local_path`].
    pub(crate) fn check_plain(path: &Path) -> Result<(), &'static str> {
        let mut components = path.components();
        match components.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                // `C:`, followed by its root below
                Prefix::Disk(_) => {
                    if components.next() != Some(Component::RootDir) {
                        return Err("not an absolute path");
                    }
                }
                // \\server\share, \\?\..., \\?\UNC\..., \\.\...: another machine, or a device
                _ => return Err("a network, verbatim or device path"),
            },
            Some(Component::RootDir) if !cfg!(windows) => {}
            _ => return Err("not an absolute path on this machine"),
        }
        for component in components {
            match component {
                Component::Normal(name) => plain_name(name)?,
                Component::ParentDir | Component::CurDir => return Err("a `..` or `.` segment"),
                Component::Prefix(_) | Component::RootDir => return Err("not a plain path"),
            }
        }
        Ok(())
    }

    /// The names Windows keeps for devices in every folder.
    const DEVICES: &[&str] = &[
        "CON",
        "PRN",
        "AUX",
        "NUL",
        "CONIN$",
        "CONOUT$",
        "CLOCK$",
        "COM0",
        "COM1",
        "COM2",
        "COM3",
        "COM4",
        "COM5",
        "COM6",
        "COM7",
        "COM8",
        "COM9",
        "COM\u{b9}",
        "COM\u{b2}",
        "COM\u{b3}",
        "LPT0",
        "LPT1",
        "LPT2",
        "LPT3",
        "LPT4",
        "LPT5",
        "LPT6",
        "LPT7",
        "LPT8",
        "LPT9",
        "LPT\u{b9}",
        "LPT\u{b2}",
        "LPT\u{b3}",
    ];

    pub(crate) fn plain_name(name: &OsStr) -> Result<(), &'static str> {
        let Some(name) = name.to_str() else {
            return Err("a name that is not Unicode");
        };
        if name.contains('\0') {
            return Err("a name with a NUL in it");
        }
        if cfg!(windows) {
            if name
                .chars()
                .any(|c| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\'))
            {
                return Err("a name with a character Windows keeps for streams, devices or wildcards");
            }
            if name.ends_with('.') || name.ends_with(' ') {
                return Err("a name Windows would shorten (a trailing dot or space)");
            }
            let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
            if DEVICES.iter().any(|d| d.eq_ignore_ascii_case(stem)) {
                return Err("a name Windows keeps for a device");
            }
        }
        Ok(())
    }

    /// A canonical folder as a `file:` URL's path spells it: on Windows `\\?\C:\a` becomes
    /// `C:\a`, and a folder that is not on a drive (`\\?\UNC\...`) has none.
    pub(crate) fn plain_root(canonical: &Path) -> Option<PathBuf> {
        let mut components = canonical.components();
        let Some(Component::Prefix(prefix)) = components.clone().next() else {
            return (!cfg!(windows)).then(|| canonical.to_path_buf());
        };
        components.next();
        let mut plain = match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => PathBuf::from(format!("{}:\\", letter as char)),
            _ => return None,
        };
        for component in components {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => plain.push(name),
                _ => return None,
            }
        }
        Some(plain)
    }

    /// Whether `path` starts with every component of `root`, compared as text: on Windows
    /// without ASCII case (its drives' names do not keep case), elsewhere exactly. The check
    /// after the disk is resolved compares exactly.
    pub(crate) fn starts_with_text(path: &Path, root: &Path) -> bool {
        let mut path = path.components();
        root.components().all(|r| {
            path.next().is_some_and(|p| match (r, p) {
                (Component::Prefix(a), Component::Prefix(b)) => match (a.kind(), b.kind()) {
                    (Prefix::Disk(x), Prefix::Disk(y)) => x.eq_ignore_ascii_case(&y),
                    _ => false,
                },
                (Component::Normal(a), Component::Normal(b)) if cfg!(windows) => {
                    a == b
                        || a.to_str()
                            .zip(b.to_str())
                            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                }
                (a, b) => a == b,
            })
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ResourceResolver for LocalFileProvider {
    fn fetch(&self, request: &ResourceRequest) -> Result<Resource, ResourceError> {
        self.fetch_with_limit(request, self.max_bytes)
    }

    fn fetch_with_limit(&self, request: &ResourceRequest, limit: u64) -> Result<Resource, ResourceError> {
        self.fetch_with_opener(request, limit, folder::open_component)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl LocalFileProvider {
    fn fetch_with_opener(
        &self,
        request: &ResourceRequest,
        limit: u64,
        open: impl FnMut(&std::fs::File, &std::ffi::OsStr, bool) -> std::io::Result<folder::Opened>,
    ) -> Result<Resource, ResourceError> {
        let limit = limit.min(self.max_bytes);
        let url = &request.url;
        if url.scheme() != "file" {
            return Err(ResourceError::Unsupported { url: url.clone() });
        }
        let unavailable = |reason: String| ResourceError::Unavailable {
            url: url.clone(),
            reason,
        };
        // the URL and the path's text first: nothing outside the folder is touched
        let path = self.path_for(url).map_err(|reason| ResourceError::Denied {
            url: url.clone(),
            reason,
        })?;
        let file = self.open_file(&path, open).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ResourceError::NotFound { url: url.clone() },
            std::io::ErrorKind::PermissionDenied => ResourceError::Denied {
                url: url.clone(),
                reason: e.to_string(),
            },
            _ => unavailable(e.to_string()),
        })?;
        let metadata = file.metadata().map_err(|e| unavailable(e.to_string()))?;
        if !metadata.is_file() {
            return Err(ResourceError::NotFound { url: url.clone() });
        }
        if metadata.len() > limit {
            return Err(ResourceError::TooLarge {
                url: url.clone(),
                limit,
                bytes_read: 0,
            });
        }
        let bytes = read_at_most(file, limit)
            .map_err(|e| unavailable(e.to_string()))?
            .ok_or_else(|| ResourceError::TooLarge {
                url: url.clone(),
                limit,
                bytes_read: limit + 1,
            })?;
        let media_type = path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(media_type_for_extension)
            .map(str::to_string);
        Ok(Resource {
            url: url.clone(),
            media_type,
            bytes,
        })
    }
}

/// Reads at most `max` bytes: `None` when there are more.
#[cfg(not(target_arch = "wasm32"))]
fn read_at_most(reader: impl std::io::Read, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let bound = max.saturating_add(1);
    let mut reader = reader.take(bound);
    let mut chunk = [0; 8192];
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let needed = bytes.len() + count;
        if needed > bytes.capacity() {
            let ceiling = usize::try_from(bound).unwrap_or(usize::MAX);
            let capacity = bytes.capacity().saturating_mul(2).max(needed).min(ceiling);
            bytes.reserve_exact(capacity - bytes.len());
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    Ok((bytes.len() as u64 <= max).then_some(bytes))
}

/// The media type usually meant by a file extension (ASCII case-insensitive).
pub fn media_type_for_extension(extension: &str) -> Option<&'static str> {
    Some(match extension.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "xhtml" | "xht" => "application/xhtml+xml",
        "css" => "text/css",
        "txt" => "text/plain",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => return None,
    })
}

/// Decodes a `data:` URL (RFC 2397, as the Fetch standard reads it): its media type
/// (`text/plain;charset=US-ASCII` when none is given) and its bytes, percent-decoded or
/// base64.
pub fn decode_data_url(url: &Url) -> Result<Resource, ResourceError> {
    decode_data_url_limited(url, MAX_FILE_BYTES)
}

/// Decodes at most the smaller of the remaining load budget and the per-file limit.
pub fn decode_data_url_limited(url: &Url, limit: u64) -> Result<Resource, ResourceError> {
    let unavailable = |reason: &str| ResourceError::Unavailable {
        url: url.clone(),
        reason: reason.to_string(),
    };
    let rest = url
        .as_str()
        .strip_prefix("data:")
        .ok_or_else(|| unavailable("not a data: URL"))?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let (header, body) = rest
        .split_once(',')
        .ok_or_else(|| unavailable("a data: URL needs a comma"))?;
    // The media type is URL metadata, separate from the payload budget. Bound it by
    // the maximum input file size even when this decoder is called outside a load.
    if header.len() as u64 > MAX_FILE_BYTES {
        return Err(ResourceError::TooLarge {
            url: url.clone(),
            limit: MAX_FILE_BYTES,
            bytes_read: 0,
        });
    }
    let header = if header.contains('%') {
        std::borrow::Cow::Owned(percent_bytes(header).collect::<Vec<_>>())
    } else {
        std::borrow::Cow::Borrowed(header.as_bytes())
    };
    let header = String::from_utf8_lossy(&header);
    let header = header.trim();
    // Fetch's data: URL processor: `;`, any spaces, then `base64` in any ASCII case
    let marked = header
        .len()
        .checked_sub(6)
        .and_then(|at| {
            header
                .get(at..)
                .filter(|tail| tail.eq_ignore_ascii_case("base64"))
                .map(|_| at)
        })
        .and_then(|at| header[..at].trim_end_matches(' ').strip_suffix(';'));
    let (media_type, base64) = match marked {
        Some(media_type) => (media_type.trim(), true),
        None => (header, false),
    };
    let limit = limit.min(MAX_FILE_BYTES) as usize;
    let mut bytes = Vec::new();
    let mut emit = |byte| {
        if bytes.len() == limit {
            return Err(ResourceError::TooLarge {
                url: url.clone(),
                limit: limit as u64,
                bytes_read: limit as u64 + 1,
            });
        }
        if bytes.len() == bytes.capacity() {
            bytes.reserve_exact(bytes.len().max(8).min(limit - bytes.len()));
        }
        bytes.push(byte);
        Ok(())
    };
    let decoded = percent_bytes(body);
    if base64 {
        let mut buffer = 0u16;
        let mut bits = 0;
        let mut padding = 0usize;
        let mut length = 0usize;
        for c in decoded.filter(|c| !c.is_ascii_whitespace()) {
            length += 1;
            if c == b'=' {
                padding += 1;
                if padding > 2 {
                    return Err(unavailable("bad base64 in a data: URL"));
                }
                continue;
            }
            let value = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return Err(unavailable("bad base64 in a data: URL")),
            };
            if padding != 0 {
                return Err(unavailable("bad base64 in a data: URL"));
            }
            buffer = (buffer << 6) | u16::from(value);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                emit((buffer >> bits) as u8)?;
            }
        }
        if bits == 6 || (padding != 0 && !length.is_multiple_of(4)) {
            return Err(unavailable("bad base64 in a data: URL"));
        }
    } else {
        for byte in decoded {
            emit(byte)?;
        }
    }
    Ok(Resource {
        url: url.clone(),
        media_type: Some(
            if media_type.is_empty() {
                "text/plain;charset=US-ASCII"
            } else {
                media_type
            }
            .to_owned(),
        ),
        bytes,
    })
}

fn percent_bytes(text: &str) -> impl Iterator<Item = u8> + '_ {
    let mut bytes = text.as_bytes().iter().copied();
    std::iter::from_fn(move || {
        let c = bytes.next()?;
        if c == b'%' {
            let mut next = bytes.clone();
            if let (Some(a), Some(b)) = (next.next(), next.next())
                && let Some(high) = (a as char).to_digit(16)
                && let Some(low) = (b as char).to_digit(16)
            {
                bytes = next;
                return Some((high * 16 + low) as u8);
            }
        }
        Some(c)
    })
}
