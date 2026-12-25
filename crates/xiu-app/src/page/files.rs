//! One bounded local capability per document. No resolver survives the load.
use lhtml_engine::DocumentInput;
use lhtml_resource::{
    Destination, LocalFileProvider, MAX_FILE_BYTES, PolicyResolver, Resource, ResourceError,
    ResourceRequest, ResourceResolver,
};
use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
};
use url::Url;

const UNREADABLE: &str = "cannot read the local page";

pub(super) struct PageFiles {
    provider: LocalFileProvider,
    refused: RefCell<HashSet<PathBuf>>,
}

impl PageFiles {
    pub(super) fn open(path: &Path) -> Result<(Self, Url, u64), String> {
        let path = std::path::absolute(path).map_err(|_| UNREADABLE)?;
        let root = path.parent().ok_or(UNREADABLE)?;
        #[cfg(windows)]
        check_local_folder(&path, root).map_err(|_| UNREADABLE)?;
        let provider = LocalFileProvider::new(root).map_err(|_| UNREADABLE)?;
        let url = Url::from_file_path(provider.root().join(path.file_name().ok_or(UNREADABLE)?))
            .map_err(|_| UNREADABLE)?;
        // Tighten the provider's bounded read to the selected file's initial size.
        // Never follow a link to obtain a size outside the capability.
        let meta = path.symlink_metadata().map_err(|_| UNREADABLE)?;
        if !meta.is_file() {
            return Err(UNREADABLE.into());
        }
        Ok((
            Self {
                provider,
                refused: RefCell::default(),
            },
            url,
            meta.len(),
        ))
    }

    pub(super) fn document(
        self,
        url: Url,
        size: u64,
    ) -> Result<(DocumentInput, PolicyResolver<Self>), String> {
        let resolver = PolicyResolver::local_only(self);
        let resource = resolver
            .fetch_with_limit(
                &ResourceRequest::new(url.clone(), Destination::Document),
                size.min(MAX_FILE_BYTES),
            )
            .map_err(|err| match err {
                ResourceError::TooLarge {
                    limit: MAX_FILE_BYTES,
                    ..
                } => "the page exceeds 64 MiB",
                ResourceError::TooLarge { .. } => "the page grew while being read",
                _ => UNREADABLE,
            })?;
        if resource.bytes.is_empty() {
            return Err("the page is empty".into());
        }
        std::str::from_utf8(&resource.bytes).map_err(|_| "the page is not UTF-8")?;
        Ok((
            DocumentInput {
                bytes: resource.bytes,
                media_type: resource.media_type.unwrap_or_else(|| "text/html".into()),
                base_url: url,
            },
            resolver,
        ))
    }
}

impl ResourceResolver for PageFiles {
    fn fetch(&self, request: &ResourceRequest) -> Result<Resource, ResourceError> {
        self.fetch_with_limit(request, MAX_FILE_BYTES)
    }

    fn fetch_with_limit(
        &self,
        request: &ResourceRequest,
        limit: u64,
    ) -> Result<Resource, ResourceError> {
        let denied = |reason| ResourceError::Denied {
            url: request.url.clone(),
            reason,
        };
        // The engine caches by (URL, destination, initiator). Queries, fragments
        // and other initiators must not reopen a file rejected on its first read.
        // A file that was read may be asked for again: a page and its stylesheet
        // often name the same image.
        let path = self.provider.path_for(&request.url).map_err(denied)?;
        #[cfg(windows)]
        let path = PathBuf::from(path.to_string_lossy().to_lowercase());
        if self.refused.borrow().contains(&path) {
            return Err(denied("file already refused".into()));
        }
        let reply = self.provider.fetch_with_limit(request, limit);
        if reply.is_err() {
            self.refused.borrow_mut().insert(path);
        }
        reply
    }
}

// Check the host-selected location before LocalFileProvider canonicalizes its root.
// Walking from the drive down avoids following a junction to inspect its children.
// Once opened, all authored references use the provider's handle-relative walk.
#[cfg(windows)]
fn check_local_folder(page: &Path, root: &Path) -> Result<(), String> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW},
        System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
    };
    lhtml_resource::check_local_path(page)?;
    let mut paths: Vec<_> = root.ancestors().collect();
    paths.reverse();
    let drive: Vec<_> = paths[0].as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: the buffer is a NUL-terminated local drive root, valid during the call.
    let kind = unsafe { GetDriveTypeW(drive.as_ptr()) };
    if !matches!(
        kind,
        DRIVE_CDROM | DRIVE_FIXED | DRIVE_RAMDISK | DRIVE_REMOVABLE
    ) {
        return Err("select a page on a local drive".to_owned());
    }
    for path in paths {
        let attrs = std::fs::symlink_metadata(path)
            .map_err(|e| format!("checking folder {}: {e}", path.display()))?
            .file_attributes();
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("select the page folder directly, outside reparse points".to_owned());
        }
    }
    Ok(())
}
