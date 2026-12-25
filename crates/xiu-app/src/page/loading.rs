//! Replacement sessions are built in isolation. A request owns its result channel,
//! so cancelling it cannot let a late reply replace a newer document.
use super::*;
use lhtml_engine::elements::ElementData;
use std::{
    path::PathBuf,
    sync::{
        Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use url::Url;

// The engine can finish its current operation, but a cancelled document
// should not start another read for its styles, fonts or images.
struct Resources<'a> {
    resolver: &'a dyn ResourceResolver,
    cancel: &'a AtomicBool,
}

impl ResourceResolver for Resources<'_> {
    fn fetch(
        &self,
        request: &lhtml_resource::ResourceRequest,
    ) -> Result<Resource, lhtml_resource::ResourceError> {
        self.fetch_with_limit(request, lhtml_resource::MAX_FILE_BYTES)
    }

    fn fetch_with_limit(
        &self,
        request: &lhtml_resource::ResourceRequest,
        limit: u64,
    ) -> Result<Resource, lhtml_resource::ResourceError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(lhtml_resource::ResourceError::Denied {
                url: request.url.clone(),
                reason: "cancelled".into(),
            });
        }
        self.resolver.fetch_with_limit(request, limit)
    }
}

type History = Vec<(Url, [f32; 2])>;

#[derive(Clone, Default)]
pub(super) struct Folds(HashMap<String, bool>);

impl Folds {
    // A stable author key survives an edit. Without one require the same
    // position and summary, so a different disclosure doesn't inherit it.
    fn key(session: &DocumentSession, index: usize) -> Option<String> {
        let doc = session.document();
        let node = doc.node_id(index)?;
        if !doc.is_html_element(node, "details") {
            return None;
        }
        for attr in ["id", "data-key"] {
            if let Some(value) = doc.attr(node, attr).filter(|v| !v.is_empty()) {
                return (value.len() <= 512).then(|| format!("{attr}:{value}"));
            }
        }
        let summary = doc.text_content(doc.details_summary(node)?);
        (summary.len() <= 512).then(|| format!("{index}:{summary}"))
    }

    pub(super) fn record(&mut self, session: &DocumentSession, index: usize, open: bool) {
        if let Some(key) = Self::key(session, index)
            && (self.0.len() < 256 || self.0.contains_key(&key))
        {
            self.0.insert(key, open);
        }
    }

    fn restore<T: TextSystem + Send>(
        mut self,
        session: &mut DocumentSession,
        engine: &mut Engine<T>,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let mut kept = Self::default();
        for index in 0..session.document().len() {
            if self.0.is_empty() {
                break;
            }
            check(cancel)?;
            if let Some(key) = Self::key(session, index)
                && let Some(open) = self.0.remove(&key)
            {
                let node = session.document().node_id(index).unwrap();
                if session.document().is_open(node) != open {
                    engine.set_element_data(session, node, ElementData::Open(open));
                }
                kept.0.insert(key, open);
            }
        }
        Ok(kept)
    }
}

enum Target {
    File(PathBuf),
    Local(Url),
}

pub(crate) struct Request {
    target: Target,
    origin: [f32; 2],
    back: History,
    pub(super) folds: Folds,
    pub(crate) generation: u64,
    pub(crate) viewport: Viewport,
}

impl Request {
    pub(crate) fn file(path: PathBuf) -> Self {
        Self::new(Target::File(path), [0.; 2], Vec::new())
    }

    pub(super) fn local(url: Url, origin: [f32; 2], back: History) -> Self {
        Self::new(Target::Local(url), origin, back)
    }

    fn new(target: Target, origin: [f32; 2], back: History) -> Self {
        Self {
            target,
            origin,
            back,
            folds: Default::default(),
            generation: 0,
            viewport: viewport(960., 540., 1.),
        }
    }

    pub(crate) fn path(&self) -> Result<PathBuf, String> {
        match &self.target {
            Target::File(p) => Ok(p.clone()),
            Target::Local(url) => url
                .to_file_path()
                .map_err(|_| "invalid local page address".into()),
        }
    }

    pub(super) fn read<T: TextSystem + GlyphRasterizer + Send>(
        self,
        mut engine: Engine<T>,
        font_file: FontFile<T>,
        cancel: &AtomicBool,
    ) -> Result<LocalPage<T>, String> {
        check(cancel)?;
        let (files, checked, size) = files::PageFiles::open(&self.path()?)?;
        let mut fragment = None;
        if let Target::Local(mut expected) = self.target {
            fragment = expected.fragment().map(str::to_owned);
            expected.set_fragment(None);
            if expected != checked {
                return Err("the page folder changed".into());
            }
        }
        let (input, resolver) = files.document(checked, size)?;
        check(cancel)?;
        let resources = Resources {
            resolver: &resolver,
            cancel,
        };
        let mut session = engine
            .load(&input, self.viewport, &resources)
            .map_err(|e| e.to_string())?;
        if !self.viewport.reduced_motion {
            engine.set_animation_time(&mut session, 0.);
        }
        check(cancel)?;
        let folds = self.folds.restore(&mut session, &mut engine, cancel)?;
        let mut page = LocalPage::from_session(session, engine, font_file, true)?;
        page.navigation.back = self.back;
        page.navigation.generation = self.generation;
        page.navigation.folds = folds;
        page.pan(self.origin);
        if let Some(f) = fragment {
            page.fragment(&f, &mut Default::default())?;
        }
        if page.failed() {
            return Err(PAGE_STOPPED.into());
        }
        Ok(page)
    }
}

fn check(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}

type ResultPage = Result<Shared, String>;
type ReadPage = fn(Request, &AtomicBool) -> ResultPage;

fn system(request: Request, cancel: &AtomicBool) -> ResultPage {
    let _time = xiu_core::timed::Timed::new("load HTML page and fonts");
    let page = request.read(
        Engine::with_system_fonts(),
        CosmicTextSystem::font_file,
        cancel,
    )?;
    Ok(Arc::new(Mutex::new(page)))
}

pub(crate) struct Pending {
    pub name: String,
    pub started: u64,
    result: mpsc::Receiver<ResultPage>,
    cancel: Arc<AtomicBool>,
}

impl Pending {
    pub fn poll(&self) -> Option<ResultPage> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(PAGE_STOPPED.into())),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue {
    running: usize,
    next: Option<Job>,
}

// At most two concurrent engine calls, so one stalled read needn't hold up
// its replacement. Keep only the newest waiting request. No idle workers.
#[derive(Default)]
pub(crate) struct Loader {
    queue: Weak<Mutex<Queue>>,
    pub(crate) read: Option<ReadPage>,
}

impl Loader {
    pub fn start(&mut self, request: Request, name: String, started: u64) -> Pending {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, result) = mpsc::channel();
        let pending = Pending {
            name,
            started,
            result,
            cancel: cancel.clone(),
        };
        let read = self.read.unwrap_or(system);
        let job: Job = Box::new(move || {
            if check(&cancel).is_ok() {
                let reply = attempt(|| read(request, &cancel)).and_then(|r| r);
                let _ = tx.send(reply);
            }
        });
        let queue = self.queue.upgrade().unwrap_or_default();
        self.queue = Arc::downgrade(&queue);
        let mut state = queue.lock().unwrap();
        if state.running == 2 {
            state.next = Some(job);
        } else {
            let workers = queue.clone();
            if std::thread::Builder::new()
                .name("HTML loader".into())
                .spawn(move || {
                    let mut job = job;
                    loop {
                        job();
                        let mut state = workers.lock().unwrap();
                        let Some(next) = state.next.take() else {
                            state.running -= 1;
                            return;
                        };
                        job = next;
                    }
                })
                .is_ok()
            {
                state.running += 1;
            }
        }
        pending
    }

    #[cfg(test)]
    pub(crate) fn fixed() -> Self {
        Self {
            read: Some(|request, cancel| {
                let page = request.read(Engine::with_fixed_font(), |_, _| None, cancel)?;
                Ok(Arc::new(Mutex::new(page)))
            }),
            ..Default::default()
        }
    }
}
