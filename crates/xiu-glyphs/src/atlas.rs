use crate::disk;
use crate::{Bitmap, Glyph, GlyphKey, Kind, Rasterizer};
use etagere::{AllocId, Allocation, AtlasAllocator, size2};
#[cfg(test)]
use std::collections::hash_map::RandomState;
#[cfg(test)]
use std::hash::BuildHasher;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{collections::HashMap, sync::Arc};

/// Two 512-square textures (R8 + RGBA8), 1.25 MiB together.
pub const DEFAULT_GPU_BYTES: usize = 5 * 512 * 512;
// 1024² R8 mask pages and 512² RGBA8 colour pages (1 MiB each) stay within
// WebGL2's 2048 texture limit and bound 64 pages per kind.
const RENDER_MASK_SIDE: u16 = 1024;
const RENDER_COLOUR_SIDE: u16 = 512;
const MAX_RENDER_PAGES: usize = 64;
const MIN_MAX_PER_REGION: usize = 1024;
const VICTIM_BATCH: usize = 32;
const HALF_LIFE_FRAMES: u64 = 64;

fn max_entries_for_region(width: u16, height: u16) -> usize {
    (usize::from(width) * usize::from(height) / 64).max(MIN_MAX_PER_REGION)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheError {
    WrongDevice,
    InvalidBudget,
    InvalidKey,
    InvalidImage,
    /// The rectangle exceeds its region or all remaining candidates are in use.
    /// Skip this draw and keep preparing other glyphs in the frame.
    Full,
    NoImage,
}

/// Texel coordinates valid until the next begin_frame. Sample with textureLoad
/// or nearest filtering to prevent bleeding from a neighbouring allocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Placement {
    pub kind: Kind,
    /// Texture page to bind for this draw.
    pub page: usize,
    pub origin: [u32; 2],
    pub size: [u16; 2],
    pub left: i32,
    pub top: i32,
}

pub(crate) struct Record {
    pub key: Arc<GlyphKey>,
    /// Actual uses since the last successful checkpoint. Preloading adds none.
    pub pending: AtomicU32,
    pub bitmap: Bitmap,
}

struct Resident {
    allocation: AllocId,
    alloc_size: [u16; 2],
    placement: Placement,
    record: Arc<Record>,
    frequency: u16,
    last_frame: u64,
}

impl Resident {
    fn frequency_at(&self, frame: u64) -> u16 {
        let epochs = frame / HALF_LIFE_FRAMES - self.last_frame / HALF_LIFE_FRAMES;
        if epochs >= u64::from(u16::BITS) {
            0
        } else {
            self.frequency >> epochs
        }
    }

    fn alloc_area(&self) -> u32 {
        u32::from(self.alloc_size[0]) * u32::from(self.alloc_size[1])
    }
}

struct Slot {
    key: Arc<GlyphKey>,
    resident: Resident,
}

#[derive(Default)]
struct SlotTable {
    slots: Vec<Option<Slot>>,
    free: Vec<usize>,
    len: usize,
}

impl SlotTable {
    fn len(&self) -> usize {
        self.len
    }

    fn insert(&mut self, key: Arc<GlyphKey>, resident: Resident) -> usize {
        let entry = Some(Slot { key, resident });
        self.len += 1;
        if let Some(slot) = self.free.pop() {
            self.slots[slot] = entry;
            slot
        } else {
            let slot = self.slots.len();
            self.slots.push(entry);
            slot
        }
    }

    fn remove(&mut self, slot: usize) -> Slot {
        let removed = self.slots[slot]
            .take()
            .expect("evicted slot must be occupied");
        self.free.push(slot);
        self.len -= 1;
        removed
    }

    fn get(&self, slot: usize) -> Option<&Slot> {
        self.slots.get(slot)?.as_ref()
    }

    fn get_mut(&mut self, slot: usize) -> Option<&mut Slot> {
        self.slots.get_mut(slot)?.as_mut()
    }

    fn iter(&self) -> impl Iterator<Item = (usize, &Slot)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| slot.as_ref().map(|s| (i, s)))
    }

    fn values(&self) -> impl Iterator<Item = &Resident> {
        self.slots.iter().flatten().map(|s| &s.resident)
    }

    #[cfg(test)]
    fn contains_key(&self, key: &GlyphKey) -> bool {
        self.slots.iter().flatten().any(|s| s.key.as_ref() == key)
    }

    #[cfg(test)]
    fn find_slot(&self, key: &GlyphKey) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .find_map(|(i, s)| s.as_ref().filter(|s| s.key.as_ref() == key).map(|_| i))
    }
}

#[cfg(test)]
impl std::ops::Index<&GlyphKey> for SlotTable {
    type Output = Resident;

    fn index(&self, key: &GlyphKey) -> &Self::Output {
        self.slots
            .iter()
            .flatten()
            .find(|s| s.key.as_ref() == key)
            .map(|s| &s.resident)
            .expect("no entry found for key")
    }
}

struct Allocated {
    allocation: AllocId,
    origin: [u32; 2],
    alloc_size: [u16; 2],
}

/// What [`Region::plan_eviction`] would do. Committing applies it; [`Region::can_fit`]
/// only asks whether a plan exists, so the two cannot drift.
struct EvictionPlan {
    /// `None` reuses the victim's existing shelf slot. `Some` replaces the allocator.
    allocator: Option<AtlasAllocator>,
    victims: Vec<Victim>,
    allocated: Allocated,
}

#[derive(Clone, Copy)]
struct Victim {
    priority: (u16, u64),
    slot: usize,
    allocation: AllocId,
    origin: [u32; 2],
    alloc_size: [u16; 2],
}

struct Region {
    allocator: AtlasAllocator,
    entries: SlotTable,
    width: u16,
    height: u16,
    top: u32,
    max_entries: usize,
    used_area: u32,
    pin_frame: u64,
    pins: usize,
    pinned_area: u32,
    #[cfg(test)]
    allocator_clones: usize,
}

impl Region {
    fn new(side: u16, top: u16) -> Self {
        let height = side / 2;
        Self {
            allocator: AtlasAllocator::new(size2(side.into(), height.into())),
            entries: SlotTable::default(),
            width: side,
            height,
            top: top.into(),
            max_entries: max_entries_for_region(side, height),
            used_area: 0,
            pin_frame: 0,
            pins: 0,
            pinned_area: 0,
            #[cfg(test)]
            allocator_clones: 0,
        }
    }

    fn total_area(&self) -> u32 {
        u32::from(self.width) * u32::from(self.height)
    }

    fn hit_slot(&mut self, slot: usize, frame: u64) -> Option<Placement> {
        self.start_pins(frame);
        let entry = &mut self.entries.get_mut(slot)?.resident;
        if entry.last_frame != frame {
            self.pins += 1;
            self.pinned_area += entry.alloc_area();
        }
        entry.frequency = entry.frequency_at(frame).saturating_add(1);
        entry.last_frame = frame;
        if entry.record.pending.load(Ordering::Relaxed) < u32::MAX {
            // Only the frame owner increments. The checkpoint worker can subtract.
            entry.record.pending.fetch_add(1, Ordering::Relaxed);
        }
        Some(entry.placement)
    }

    fn start_pins(&mut self, frame: u64) {
        if self.pin_frame != frame {
            self.pin_frame = frame;
            self.pins = 0;
            self.pinned_area = 0;
        }
    }

    fn placed_allocation(&self, allocation: Allocation, req_w: u16, req_h: u16) -> Allocated {
        let min = allocation.rectangle.min;
        Allocated {
            allocation: allocation.id,
            origin: [min.x as u32, self.top + min.y as u32],
            alloc_size: [req_w, req_h],
        }
    }

    fn remove_victim(&mut self, slot: usize) -> Slot {
        let removed = self.entries.remove(slot);
        self.used_area -= removed.resident.alloc_area();
        removed
    }

    fn try_allocate_free(&mut self, req_w: u16, req_h: u16) -> Option<Allocated> {
        if req_w == 0
            || req_h == 0
            || req_w > self.width
            || req_h > self.height
            || self.entries.len() >= self.max_entries
        {
            return None;
        }
        let req_area = u32::from(req_w) * u32::from(req_h);
        if self.total_area() - self.used_area < req_area {
            return None;
        }
        let size = size2(req_w.into(), req_h.into());
        let allocation = self.allocator.allocate(size)?;
        Some(self.placed_allocation(allocation, req_w, req_h))
    }

    fn allocate_evicting(
        &mut self,
        req_w: u16,
        req_h: u16,
        frame: u64,
        mut on_evict: impl FnMut(Arc<GlyphKey>),
    ) -> Result<Allocated, CacheError> {
        let plan = self.plan_eviction(req_w, req_h, frame)?;
        Ok(self.commit_eviction(plan, &mut on_evict))
    }

    /// Whether `insert` would place `req_w`×`req_h` on this frame: a free shelf
    /// first, otherwise the same eviction plan insert commits.
    fn can_fit(&mut self, req_w: u16, req_h: u16, frame: u64) -> bool {
        if self.undoable_free(req_w, req_h) {
            return true;
        }
        self.plan_eviction(req_w, req_h, frame).is_ok()
    }

    /// `try_allocate_free`, then give the shelf slot back. `true` means insert
    /// would take that slot without evicting.
    fn undoable_free(&mut self, req_w: u16, req_h: u16) -> bool {
        let Some(allocated) = self.try_allocate_free(req_w, req_h) else {
            return false;
        };
        self.allocator.deallocate(allocated.allocation);
        true
    }

    fn plan_eviction(
        &mut self,
        req_w: u16,
        req_h: u16,
        frame: u64,
    ) -> Result<EvictionPlan, CacheError> {
        if req_w == 0 || req_h == 0 || req_w > self.width || req_h > self.height {
            return Err(CacheError::Full);
        }
        self.start_pins(frame);
        let req_area = u32::from(req_w) * u32::from(req_h);
        if self.pins == self.entries.len() || self.total_area() - self.pinned_area < req_area {
            return Err(CacheError::Full);
        }
        let mut victims: Vec<Victim> = self
            .entries
            .iter()
            .filter_map(|(slot, entry)| {
                let r = &entry.resident;
                (r.last_frame != frame).then(|| Victim {
                    priority: (r.frequency_at(frame), r.last_frame),
                    slot,
                    allocation: r.allocation,
                    origin: r.placement.origin,
                    alloc_size: r.alloc_size,
                })
            })
            .collect();
        if victims.is_empty() {
            return Err(CacheError::Full);
        }
        let best_idx = victims
            .iter()
            .enumerate()
            .min_by_key(|(_, v)| v.priority)
            .expect("victims is non-empty")
            .0;
        victims.swap(0, best_idx);
        let first = victims[0];
        let first_area = u32::from(first.alloc_size[0]) * u32::from(first.alloc_size[1]);
        if first.alloc_size[0] >= req_w
            && first.alloc_size[1] >= req_h
            && first_area <= req_area.saturating_add(req_area / 4)
        {
            return Ok(EvictionPlan {
                allocator: None,
                victims: vec![first],
                allocated: Allocated {
                    allocation: first.allocation,
                    origin: first.origin,
                    alloc_size: first.alloc_size,
                },
            });
        }
        let size = size2(req_w.into(), req_h.into());
        // At the entry cap a free shelf can still take the bitmap. One victim
        // is dropped so the count does not grow. Done on a copy: a rejected
        // can_fit must not leave the live allocator holding that shelf.
        if self.entries.len() >= self.max_entries {
            let mut trial = self.allocator.clone();
            if let Some(allocation) = trial.allocate(size) {
                trial.deallocate(first.allocation);
                return Ok(EvictionPlan {
                    allocator: Some(trial),
                    victims: vec![first],
                    allocated: self.placed_allocation(allocation, req_w, req_h),
                });
            }
        }
        // One resident is not special. Deallocating it on the live allocator and
        // expecting a new shelf aborts when the trial cannot place the bitmap,
        // and the slot still holds the freed id. The copy below returns Full
        // with this region unchanged.
        #[cfg(test)]
        {
            self.allocator_clones += 1;
        }
        let mut trial = self.allocator.clone();
        trial.deallocate(first.allocation);
        if let Some(allocation) = trial.allocate(size) {
            return Ok(EvictionPlan {
                allocator: Some(trial),
                victims: vec![first],
                allocated: self.placed_allocation(allocation, req_w, req_h),
            });
        }
        let mut offset = 1;
        while offset < victims.len() {
            let end = (offset + VICTIM_BATCH).min(victims.len());
            let tail = &mut victims[offset..];
            let batch_len = end - offset;
            if batch_len < tail.len() {
                tail.select_nth_unstable_by_key(batch_len, |v| v.priority);
            }
            tail[..batch_len].sort_unstable_by_key(|v| v.priority);
            let mut placed = None;
            let mut taken = 0;
            for (step, victim) in victims[offset..end].iter().enumerate() {
                trial.deallocate(victim.allocation);
                if let Some(allocation) = trial.allocate(size) {
                    placed = Some(allocation);
                    taken = offset + step;
                    break;
                }
            }
            if let Some(allocation) = placed {
                return Ok(EvictionPlan {
                    allocator: Some(trial),
                    victims: victims[..=taken].to_vec(),
                    allocated: self.placed_allocation(allocation, req_w, req_h),
                });
            }
            offset = end;
        }
        Err(CacheError::Full)
    }

    fn commit_eviction(
        &mut self,
        plan: EvictionPlan,
        on_evict: &mut impl FnMut(Arc<GlyphKey>),
    ) -> Allocated {
        if let Some(allocator) = plan.allocator {
            self.allocator = allocator;
        }
        for victim in plan.victims {
            let removed = self.remove_victim(victim.slot);
            on_evict(removed.key);
        }
        plan.allocated
    }

    fn commit_insert(
        &mut self,
        key: Arc<GlyphKey>,
        bitmap: &Bitmap,
        record: Arc<Record>,
        frequency: u32,
        frame: u64,
        allocated: Allocated,
    ) -> (usize, Placement) {
        self.start_pins(frame);
        let alloc_area = u32::from(allocated.alloc_size[0]) * u32::from(allocated.alloc_size[1]);
        self.pins += 1;
        self.pinned_area += alloc_area;
        self.used_area += alloc_area;
        let placement = Placement {
            kind: key.kind,
            page: 0,
            origin: allocated.origin,
            size: [bitmap.width, bitmap.height],
            left: bitmap.left,
            top: bitmap.top,
        };
        let slot = self.entries.insert(
            key,
            Resident {
                allocation: allocated.allocation,
                alloc_size: allocated.alloc_size,
                placement,
                frequency: frequency.clamp(1, u16::MAX.into()) as u16,
                record,
                last_frame: frame,
            },
        );
        (slot, placement)
    }

    #[cfg(test)]
    fn hit(&mut self, key: &GlyphKey, frame: u64) -> Option<Placement> {
        let slot = self.entries.find_slot(key)?;
        self.hit_slot(slot, frame)
    }

    #[cfg(test)]
    fn insert(
        &mut self,
        key: Arc<GlyphKey>,
        bitmap: &Bitmap,
        record: Arc<Record>,
        frequency: u32,
        frame: u64,
    ) -> Result<Placement, CacheError> {
        if bitmap.width == 0
            || bitmap.height == 0
            || bitmap.width > self.width
            || bitmap.height > self.height
        {
            return Err(CacheError::Full);
        }
        let allocated = if let Some(allocated) = self.try_allocate_free(bitmap.width, bitmap.height)
        {
            allocated
        } else {
            self.allocate_evicting(bitmap.width, bitmap.height, frame, |_| {})?
        };
        Ok(self
            .commit_insert(key, bitmap, record, frequency, frame, allocated)
            .1)
    }
}

struct Atlas {
    textures: Vec<TexturePage>,
    pages: Pages,
}

struct TexturePage {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

struct Regions {
    // Physically separate halves keep both packing and eviction independent.
    terminal: Region,
    page: Region,
}

impl TexturePage {
    fn new(device: &wgpu::Device, side: u16, format: wgpu::TextureFormat) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Xiu glyph atlas"),
            size: wgpu::Extent3d {
                width: side.into(),
                height: side.into(),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Self {
            view: texture.create_view(&Default::default()),
            texture,
        }
    }
}

#[derive(Clone, Copy)]
struct EntryLoc {
    page: usize,
    slot: usize,
}

#[cfg(test)]
#[derive(Clone)]
struct CountingBuildHasher {
    inner: RandomState,
    probes: Arc<AtomicUsize>,
}

#[cfg(test)]
impl Default for CountingBuildHasher {
    fn default() -> Self {
        Self {
            inner: RandomState::new(),
            probes: Arc::new(AtomicUsize::new(0)),
        }
    }
}

#[cfg(test)]
impl BuildHasher for CountingBuildHasher {
    type Hasher = <RandomState as BuildHasher>::Hasher;

    fn build_hasher(&self) -> Self::Hasher {
        self.probes.fetch_add(1, Ordering::Relaxed);
        self.inner.build_hasher()
    }
}

#[cfg(test)]
type IndexMap<K, V> = HashMap<K, V, CountingBuildHasher>;
#[cfg(not(test))]
type IndexMap<K, V> = HashMap<K, V>;

struct Pages {
    regions: Vec<Regions>,
    index: IndexMap<Arc<GlyphKey>, EntryLoc>,
    side: u16,
    limit: usize,
    /// How many glyphs were ever put out for another one.
    evictions: u64,
}

impl Pages {
    fn new(side: u16, limit: usize) -> Self {
        Self {
            regions: vec![Regions::new(side)],
            index: IndexMap::default(),
            side,
            limit,
            evictions: 0,
        }
    }

    #[cfg(test)]
    fn hash_probes(&self) -> usize {
        self.index.hasher().probes.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn reset_hash_probes(&self) {
        self.index.hasher().probes.store(0, Ordering::Relaxed);
    }

    fn peek(&self, key: &GlyphKey) -> Option<Placement> {
        let &loc = self.index.get(key)?;
        let entry = self.regions[loc.page]
            .region_ref(&key.glyph)
            .entries
            .get(loc.slot)?;
        Some(Placement {
            page: loc.page,
            ..entry.resident.placement
        })
    }

    fn hit(&mut self, key: &GlyphKey, frame: u64) -> Option<Placement> {
        let &loc = self.index.get(key)?;
        let placement = self.regions[loc.page]
            .region(&key.glyph)
            .hit_slot(loc.slot, frame)?;
        Some(Placement {
            page: loc.page,
            ..placement
        })
    }

    fn repin(&mut self, key: &GlyphKey, expected: Placement, frame: u64) -> bool {
        let Some(&loc) = self.index.get(key) else {
            return false;
        };
        if loc.page != expected.page {
            return false;
        }
        self.regions[loc.page]
            .region(&key.glyph)
            .hit_slot(loc.slot, frame)
            .is_some_and(|p| {
                Placement {
                    page: loc.page,
                    ..p
                } == expected
            })
    }

    fn can_fit(&mut self, key: &GlyphKey, size: [u16; 2], frame: u64) -> bool {
        if self.peek(key).is_some() {
            return true;
        }
        let [w, h] = size;
        if w == 0 || h == 0 || w > self.side || h > self.side / 2 {
            return false;
        }
        if self.regions.len() < self.limit {
            return true;
        }
        self.regions
            .iter_mut()
            .any(|regions| regions.region(&key.glyph).can_fit(w, h, frame))
    }

    fn insert(
        &mut self,
        key: &Arc<GlyphKey>,
        bitmap: &Bitmap,
        record: &Arc<Record>,
        frequency: u32,
        frame: u64,
    ) -> Result<Placement, CacheError> {
        if bitmap.width == 0
            || bitmap.height == 0
            || bitmap.width > self.side
            || bitmap.height > self.side / 2
        {
            return Err(CacheError::Full);
        }
        let Self {
            regions,
            index,
            side,
            limit,
            evictions,
        } = self;
        // Pass 1: take a free shelf on any existing page before evicting anything.
        for (page, page_regions) in regions.iter_mut().enumerate() {
            let region = page_regions.region(&key.glyph);
            if let Some(allocated) = region.try_allocate_free(bitmap.width, bitmap.height) {
                let (slot, placement) = region.commit_insert(
                    key.clone(),
                    bitmap,
                    record.clone(),
                    frequency,
                    frame,
                    allocated,
                );
                index.insert(key.clone(), EntryLoc { page, slot });
                return Ok(Placement { page, ..placement });
            }
        }
        // Pass 2: evict unpinned entries on an existing page, skipping pages whose
        // unpinned area cannot fit the bitmap in O(1).
        for (page, page_regions) in regions.iter_mut().enumerate() {
            let region = page_regions.region(&key.glyph);
            if let Ok(allocated) =
                region.allocate_evicting(bitmap.width, bitmap.height, frame, |evicted| {
                    xiu_perf::counter("atlas.evictions", 1);
                    *evictions += 1;
                    index.remove(evicted.as_ref());
                })
            {
                let (slot, placement) = region.commit_insert(
                    key.clone(),
                    bitmap,
                    record.clone(),
                    frequency,
                    frame,
                    allocated,
                );
                index.insert(key.clone(), EntryLoc { page, slot });
                return Ok(Placement { page, ..placement });
            }
        }
        // Pass 3: allocate a new page when under the page limit.
        let page = regions.len();
        if page == *limit {
            return Err(CacheError::Full);
        }
        let mut page_regions = Regions::new(*side);
        let region = page_regions.region(&key.glyph);
        let allocated = region
            .try_allocate_free(bitmap.width, bitmap.height)
            .ok_or(CacheError::Full)?;
        let (slot, placement) = region.commit_insert(
            key.clone(),
            bitmap,
            record.clone(),
            frequency,
            frame,
            allocated,
        );
        regions.push(page_regions);
        index.insert(key.clone(), EntryLoc { page, slot });
        Ok(Placement { page, ..placement })
    }
}

impl Atlas {
    fn new(device: &wgpu::Device, side: u16, format: wgpu::TextureFormat) -> Self {
        Self {
            textures: vec![TexturePage::new(device, side, format)],
            pages: Pages::new(side, 1),
        }
    }
}

impl Regions {
    fn new(side: u16) -> Self {
        Self {
            terminal: Region::new(side, 0),
            page: Region::new(side, side / 2),
        }
    }
    fn region(&mut self, glyph: &Glyph) -> &mut Region {
        match glyph {
            Glyph::Terminal { .. } => &mut self.terminal,
            Glyph::Font(_) => &mut self.page,
        }
    }
    fn region_ref(&self, glyph: &Glyph) -> &Region {
        match glyph {
            Glyph::Terminal { .. } => &self.terminal,
            Glyph::Font(_) => &self.page,
        }
    }
}

/// The device as the cache shares it: an `Arc`, since the disk preload may
/// hand it across threads.
/// The cache checks device identity by this allocation.
pub type SharedDevice = Arc<wgpu::Device>;

/// What a [`GlyphCache`] holds, in bytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AtlasMemory {
    /// The texture pages. A page once needed stays for the glyphs of later frames.
    pub textures: usize,
    /// The most `textures` can reach.
    pub limit: usize,
    /// The resident glyphs' bitmaps in main memory: never more than the pages they are on.
    pub bitmaps: usize,
}

/// Share this object among all painters using the device/queue pair returned
/// by request_device. Font keys are portable. Views and placements are local.
pub struct GlyphCache {
    device: SharedDevice,
    queue: wgpu::Queue,
    mask: Atlas,
    colour: Atlas,
    frame: u64,
    pub(crate) writer: Option<disk::Writer>,
}

impl GlyphCache {
    pub fn new(
        device: &SharedDevice,
        queue: &wgpu::Queue,
        budget: usize,
    ) -> Result<Self, CacheError> {
        let side = (budget / 5)
            .isqrt()
            .min(device.limits().max_texture_dimension_2d as usize)
            .min(2048) as u16
            & !1;
        if side < 16 {
            return Err(CacheError::InvalidBudget);
        }
        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            mask: Atlas::new(device, side, wgpu::TextureFormat::R8Unorm),
            colour: Atlas::new(device, side, wgpu::TextureFormat::Rgba8Unorm),
            frame: 1,
            writer: None,
        })
    }

    /// Start with one page per kind (1024² R8 mask, 512² RGBA8 colour) and
    /// allocate additional pages under pin pressure. Explicit-budget callers of
    /// `new` retain their single-page bound.
    pub fn for_renderer(device: &SharedDevice, queue: &wgpu::Queue) -> Self {
        let max_dim = device.limits().max_texture_dimension_2d.min(2048) as u16 & !1;
        let mask_side = RENDER_MASK_SIDE.min(max_dim);
        let colour_side = RENDER_COLOUR_SIDE.min(max_dim);
        assert!(
            mask_side >= 16 && colour_side >= 16,
            "renderer atlas fits WebGL2"
        );
        let mut mask = Atlas::new(device, mask_side, wgpu::TextureFormat::R8Unorm);
        mask.pages.limit = MAX_RENDER_PAGES;
        let mut colour = Atlas::new(device, colour_side, wgpu::TextureFormat::Rgba8Unorm);
        colour.pages.limit = MAX_RENDER_PAGES;
        Self {
            device: device.clone(),
            queue: queue.clone(),
            mask,
            colour,
            frame: 1,
            writer: None,
        }
    }

    fn atlas(&mut self, kind: Kind) -> &mut Atlas {
        match kind {
            Kind::Mask => &mut self.mask,
            Kind::Colour => &mut self.colour,
        }
    }

    pub(crate) fn check(&self, device: &wgpu::Device) -> Result<(), CacheError> {
        // Native wgpu ids can coincide across independently created Instances.
        // Use the same Arc allocation in both clients (cloning the Arc is fine).
        if std::ptr::eq(device, self.device.as_ref()) {
            Ok(())
        } else {
            Err(CacheError::WrongDevice)
        }
    }
    /// Counted here, where the pages and the bitmaps kept for the warm pack are.
    pub fn memory(&self) -> AtlasMemory {
        AtlasMemory {
            textures: self.page_bytes(|a| a.textures.len()),
            limit: self.page_bytes(|a| a.pages.limit),
            bitmaps: self.residents().map(|r| r.bitmap.pixels.len()).sum(),
        }
    }

    fn page_bytes(&self, pages: impl Fn(&Atlas) -> usize) -> usize {
        let of = |a: &Atlas| pages(a) * usize::from(a.pages.side).pow(2);
        of(&self.mask) + 4 * of(&self.colour)
    }

    /// First-page view for fixed-budget callers of `new`.
    pub fn view(
        &self,
        device: &wgpu::Device,
        kind: Kind,
    ) -> Result<&wgpu::TextureView, CacheError> {
        self.page_view(device, kind, 0)
    }

    /// Bind the page in the returned placement. Existing views and coordinates
    /// remain valid when another page is allocated.
    pub fn page_view(
        &self,
        device: &wgpu::Device,
        kind: Kind,
        page: usize,
    ) -> Result<&wgpu::TextureView, CacheError> {
        self.check(device)?;
        let atlas = match kind {
            Kind::Mask => &self.mask,
            Kind::Colour => &self.colour,
        };
        atlas
            .textures
            .get(page)
            .map(|p| &p.view)
            .ok_or(CacheError::Full)
    }
    /// How many glyphs were ever put out of the atlas for another one. A caller that draws
    /// placements it was given in an earlier frame compares this: while it is the same, every
    /// one of them still holds its glyph.
    pub fn evictions(&self) -> u64 {
        self.mask.pages.evictions + self.colour.pages.evictions
    }

    /// Call once across both consumers, after submitting all preceding draws.
    pub fn begin_frame(&mut self) {
        if xiu_perf::enabled() {
            xiu_perf::counter("atlas.bytes", self.page_bytes(|a| a.textures.len()) as u64);
            if self.frame.is_multiple_of(120) {
                xiu_perf::memory()
            }
        }
        self.frame = self.frame.checked_add(1).expect("frame counter exhausted");
    }

    /// Refresh a resident image's count and frame pin. A page painter can
    /// probe both kinds before swash determines the content of a new glyph.
    pub fn lookup(
        &mut self,
        device: &wgpu::Device,
        key: &GlyphKey,
    ) -> Result<Option<Placement>, CacheError> {
        self.check(device)?;
        if !key.valid() {
            return Err(CacheError::InvalidKey);
        }
        let frame = self.frame;
        Ok(self.atlas(key.kind).pages.hit(key, frame))
    }

    /// Refresh a prepared draw directly on its page. A missing or moved glyph
    /// means the caller must prepare its geometry again.
    pub fn repin(
        &mut self,
        device: &wgpu::Device,
        key: &GlyphKey,
        expected: Placement,
    ) -> Result<bool, CacheError> {
        self.check(device)?;
        let frame = self.frame;
        Ok(self.atlas(key.kind).pages.repin(key, expected, frame))
    }

    /// Whether a bitmap of `size` could fit in `key`'s atlas on the current
    /// frame (already resident, on a free shelf, by evicting unpinned entries,
    /// or on a new page) without disturbing current-frame pins.
    ///
    /// Callers that skipped keys after [`CacheError::Full`] can re-pin their
    /// existing placements on a later frame and check only the missing keys
    /// here: a permanent overflow stays `false`, while a transient overflow
    /// becomes `true` once competing pins from an earlier frame are gone.
    pub fn can_fit(
        &mut self,
        device: &wgpu::Device,
        key: &GlyphKey,
        size: [u16; 2],
    ) -> Result<bool, CacheError> {
        self.check(device)?;
        if !key.valid() {
            return Err(CacheError::InvalidKey);
        }
        let frame = self.frame;
        Ok(self.atlas(key.kind).pages.can_fit(key, size, frame))
    }

    pub fn get(
        &mut self,
        device: &wgpu::Device,
        key: &GlyphKey,
        rasterizer: &mut impl Rasterizer,
    ) -> Result<Placement, CacheError> {
        if let Some(found) = self.lookup(device, key)? {
            return Ok(found);
        }
        if let Glyph::Terminal { cell: [w, h], .. } = key.glyph {
            let side = self.atlas(key.kind).pages.side;
            if w > side || h > side / 2 {
                return Err(CacheError::Full);
            }
        }
        let bitmap = rasterizer.rasterize(key).ok_or(CacheError::NoImage)?;
        self.upload(key.clone(), bitmap, 0)
    }
    pub(crate) fn upload(
        &mut self,
        key: GlyphKey,
        bitmap: Bitmap,
        restored_count: u32,
    ) -> Result<Placement, CacheError> {
        if !bitmap.valid(&key) {
            return Err(CacheError::InvalidImage);
        }
        // A warm set can be installed into an already populated cache.
        if restored_count != 0
            && let Some(placement) = self.atlas(key.kind).pages.peek(&key)
        {
            return Ok(placement);
        }
        let frame = self.frame;
        let key = Arc::new(key);
        let record = Arc::new(Record {
            key: key.clone(),
            pending: AtomicU32::new(u32::from(restored_count == 0)),
            bitmap,
        });
        let bitmap = &record.bitmap;
        let queue = self.queue.clone();
        let device = self.device.clone();
        let atlas = self.atlas(key.kind);
        let placement = atlas
            .pages
            .insert(&key, bitmap, &record, restored_count, frame)?;
        if placement.page == atlas.textures.len() {
            let format = atlas.textures[0].texture.format();
            atlas
                .textures
                .push(TexturePage::new(&device, atlas.pages.side, format));
        }
        let [x, y] = placement.origin;
        let destination = wgpu::TexelCopyTextureInfo {
            texture: &atlas.textures[placement.page].texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        };
        let _upload = xiu_perf::span("atlas.upload");
        xiu_perf::counter("atlas.upload.bytes", bitmap.pixels.len() as u64);
        queue.write_texture(
            destination,
            &bitmap.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(u32::from(bitmap.width) * key.kind.channels() as u32),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: bitmap.width.into(),
                height: bitmap.height.into(),
                depth_or_array_layers: 1,
            },
        );
        if let Some(writer) = &self.writer {
            writer.track(&record);
        }
        Ok(placement)
    }

    pub(crate) fn residents(&self) -> impl Iterator<Item = &Arc<Record>> {
        self.mask
            .pages
            .regions
            .iter()
            .chain(&self.colour.pages.regions)
            .flat_map(|regions| [&regions.terminal, &regions.page])
            .flat_map(|r| r.entries.values().map(|e| &e.record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{key, record};

    #[test]
    fn scale_two_screen_of_distinct_wide_cjk_cells_fits_across_pages() {
        let side = (DEFAULT_GPU_BYTES / 5).isqrt() as u16;
        let mut pages = Pages::new(side, MAX_RENDER_PAGES);
        let (width, height) = (40, 44); // two 20px columns at 2x
        let visible = (2560 / u32::from(width)) * (1400 / u32::from(height));
        let mut placed = Vec::new();
        for i in 0..visible {
            let mut r = record(i, 1, width, height);
            let key = Arc::make_mut(&mut Arc::get_mut(&mut r).unwrap().key);
            key.strike.scale_bits = 2f64.to_bits();
            key.strike.raster_version = crate::RasterVersion::Terminal(1);
            key.glyph = Glyph::Terminal {
                grapheme: char::from_u32(0x4e00 + i).unwrap().to_string().into(),
                cell: [width, height],
                source: [0; 32],
            };
            let placement = pages.insert(&r.key, &r.bitmap, &r, 1, 1).unwrap();
            assert!(placement.origin[1] + u32::from(height) <= u32::from(side / 2));
            placed.push((r.key.clone(), placement));
        }
        assert_eq!(placed.len(), 1984);
        assert!(pages.regions.len() > 1);
        for (key, placement) in placed {
            assert_eq!(pages.hit(&key, 2), Some(placement));
        }
    }

    #[test]
    fn page_churn_cannot_take_terminal_texels() {
        let mut regions = Regions::new(16);
        let r = record(1, 1, 16, 8);
        let prompt = Arc::new(GlyphKey {
            strike: crate::Strike {
                raster_version: crate::RasterVersion::Terminal(1),
                ..key(1).strike
            },
            glyph: Glyph::Terminal {
                source: [0; 32],
                grapheme: "$".into(),
                cell: [16, 8],
            },
            ..key(1)
        });
        let place = regions
            .region(&prompt.glyph)
            .insert(prompt.clone(), &r.bitmap, r.clone(), 1, 1)
            .unwrap();
        for frame in 2..80 {
            let page = record(frame, 1, 16, 8);
            let pos = regions
                .region(&page.key.glyph)
                .insert(
                    page.key.clone(),
                    &page.bitmap,
                    page.clone(),
                    1,
                    frame.into(),
                )
                .unwrap();
            assert!(pos.origin[1] >= place.origin[1] + 8);
        }
        assert_eq!(regions.region(&prompt.glyph).hit(&prompt, 80), Some(place));
    }

    #[test]
    fn pinned_obstacle_preserves_victims_and_their_hits_on_full() {
        let mut region = Region::new(64, 0);
        let mut placements = Vec::new();
        for id in 0..4 {
            let r = record(id, 1, 16, 32);
            let place = region
                .insert(r.key.clone(), &r.bitmap, r.clone(), 1, 1)
                .unwrap();
            placements.push(place);
        }
        region.hit(&key(1), 2);
        region.hit(&key(2), 3);
        let big = record(4, 1, 64, 32);
        assert_eq!(
            region.insert(big.key.clone(), &big.bitmap, big.clone(), 1, 3),
            Err(CacheError::Full)
        );
        for (id, place) in placements.into_iter().enumerate() {
            assert_eq!(region.entries[&key(id as u32)].placement, place);
        }
        assert_eq!(
            region.entries[&key(1)]
                .record
                .pending
                .load(Ordering::Relaxed),
            2
        );
        // Once the obstacle is unpinned the same request can reclaim all four.
        region
            .insert(big.key.clone(), &big.bitmap, big.clone(), 1, 4)
            .unwrap();
        assert_eq!(region.entries.len(), 1);
    }

    #[test]
    fn stale_restored_and_accumulated_hits_yield_to_recent_use() {
        let mut region = Region::new(64, 0);
        let add = |region: &mut Region, id, frequency, frame| {
            let r = record(id, 1, 16, 32);
            region
                .insert(r.key.clone(), &r.bitmap, r.clone(), frequency, frame)
                .unwrap()
        };
        add(&mut region, 1, u32::MAX, 1);
        add(&mut region, 2, 1, 1);
        for _ in 0..4096 {
            region.hit(&key(2), 1);
        }
        // Revisiting an old glyph counts just the aged history plus this hit.
        let frame = 16 * HALF_LIFE_FRAMES;
        region.hit(&key(2), frame);
        assert_eq!(region.entries[&key(2)].frequency, 1);
        for id in 3..=5 {
            add(&mut region, id, 1, frame);
        }
        assert!(!region.entries.contains_key(&key(1)));
        // The formerly hot glyph is now tied with its contemporaries.
        for id in 3..=5 {
            region.hit(&key(id), frame + 1);
        }
        add(&mut region, 6, 1, frame + 2);
        assert!(!region.entries.contains_key(&key(2)));
    }

    #[test]
    fn eviction_respects_frequency_then_recency_and_frame_pins() {
        let mut region = Region::new(64, 0);
        let insert = |region: &mut Region, id, count, frame| {
            let r = record(id, count, 16, 32);
            region.insert(r.key.clone(), &r.bitmap, r.clone(), count, frame)
        };
        for (id, count, frame) in [(1, 9, 1), (2, 2, 2), (3, 2, 3), (4, 1, 4)] {
            insert(&mut region, id, count, frame).unwrap();
        }
        insert(&mut region, 5, 1, 4).unwrap();
        assert!(!region.entries.contains_key(&key(2)));
        assert!(region.hit(&key(3), 4).is_some());
        assert_eq!(region.entries[&key(3)].frequency, 3);
        // Even the hottest older entry yields to this frame's three pins.
        insert(&mut region, 6, 1, 4).unwrap();
        assert!(!region.entries.contains_key(&key(1)));
        assert_eq!(insert(&mut region, 7, 1, 4), Err(CacheError::Full));
    }

    #[test]
    fn unified_index_hashes_once_per_lookup_across_eight_pages() {
        let mut pages = Pages::new(64, 16);
        let mut last_page = Vec::new();
        for id in 0..32u32 {
            let r = record(id, 1, 16, 32);
            let placement = pages.insert(&r.key, &r.bitmap, &r, 1, 1).unwrap();
            if placement.page == 7 {
                last_page.push((r.key.clone(), placement));
            }
        }
        assert_eq!(pages.regions.len(), 8);
        assert_eq!(last_page.len(), 4);

        let misses: Vec<_> = (10_000..15_000u32).map(key).collect();
        pages.reset_hash_probes();
        for i in 0..5_000 {
            let (k, expected) = &last_page[i % last_page.len()];
            assert_eq!(pages.hit(k, 2), Some(*expected));
        }
        for miss in &misses {
            assert_eq!(pages.hit(miss, 2), None);
        }
        assert_eq!(pages.hash_probes(), 10_000);
    }

    #[test]
    fn insert_takes_free_shelf_on_older_page_before_evicting_full_newer_page() {
        let mut pages = Pages::new(64, 4);
        let r0 = record(0, 1, 32, 32);
        let r1 = record(1, 1, 16, 32);
        let r2 = record(2, 1, 32, 32);
        let r3 = record(3, 1, 32, 32);
        let p0 = pages.insert(&r0.key, &r0.bitmap, &r0, 1, 1).unwrap();
        let p1 = pages.insert(&r1.key, &r1.bitmap, &r1, 1, 1).unwrap();
        let p2 = pages.insert(&r2.key, &r2.bitmap, &r2, 1, 1).unwrap();
        let p3 = pages.insert(&r3.key, &r3.bitmap, &r3, 1, 1).unwrap();
        assert_eq!(pages.regions.len(), 2);
        assert_eq!([p0.page, p1.page, p2.page, p3.page], [0, 0, 1, 1]);

        // On frame 2 page 1 is full and unpinned while page 0 still has a 16x32 free shelf.
        let r4 = record(4, 1, 16, 32);
        let p4 = pages.insert(&r4.key, &r4.bitmap, &r4, 1, 2).unwrap();
        assert_eq!(p4.page, 0);
        assert_eq!(pages.regions.len(), 2);
        for (r, expected) in [(&r0, p0), (&r1, p1), (&r2, p2), (&r3, p3), (&r4, p4)] {
            assert_eq!(pages.hit(&r.key, 2), Some(expected));
        }
        // Nothing was put out so far, and the count says so. With every page full and no
        // more allowed, the next glyph takes another one's place on a later frame: counted.
        assert_eq!(pages.evictions, 0);
        pages.limit = 2;
        let r5 = record(5, 1, 32, 32);
        pages.insert(&r5.key, &r5.bitmap, &r5, 1, 3).unwrap();
        assert!(pages.evictions >= 1, "{}", pages.evictions);
        assert_eq!(pages.regions.len(), 2);
    }

    #[test]
    fn hidpi_2x_six_thousand_wide_glyphs_fit_within_twenty_four_pages() {
        assert_eq!(RENDER_MASK_SIDE, 1024);
        assert_eq!(RENDER_COLOUR_SIDE, 512);
        let mut pages = Pages::new(RENDER_MASK_SIDE, MAX_RENDER_PAGES);
        let (width, height) = (40, 42);
        let mut placed = Vec::with_capacity(6_000);
        for i in 0..6_000u32 {
            let mut r = record(i, 1, width, height);
            let k = Arc::make_mut(&mut Arc::get_mut(&mut r).unwrap().key);
            k.strike.scale_bits = 2f64.to_bits();
            k.strike.raster_version = crate::RasterVersion::Terminal(1);
            k.glyph = Glyph::Terminal {
                grapheme: char::from_u32(0x4e00 + i).unwrap().to_string().into(),
                cell: [width, height],
                source: [0; 32],
            };
            let placement = pages
                .insert(&r.key, &r.bitmap, &r, 1, 1)
                .expect("6,000 40x42 glyphs must fit without CacheError::Full");
            assert!(placement.origin[1] + u32::from(height) <= u32::from(RENDER_MASK_SIDE / 2));
            placed.push((r.key.clone(), placement));
        }
        assert!(
            pages.regions.len() <= 24,
            "expected <= 24 pages at 1024x1024, got {}",
            pages.regions.len()
        );
        for (k, expected) in placed {
            assert_eq!(pages.hit(&k, 2), Some(expected));
        }

        // Scaled entry cap allows >1024 small glyphs in a single 1024x512 region.
        let mut small = Region::new(RENDER_MASK_SIDE, 0);
        assert!(small.max_entries > MIN_MAX_PER_REGION);
        for id in 0..1_200u32 {
            let r = record(id, 1, 8, 8);
            small
                .insert(r.key.clone(), &r.bitmap, r.clone(), 1, 1)
                .expect("scaled region cap holds >1024 small glyphs");
        }
        assert_eq!(small.entries.len(), 1_200);
    }

    #[test]
    fn eviction_reuses_single_victim_without_cloning_and_skips_insufficient_unpinned_area() {
        let mut region = Region::new(128, 0);
        for id in 0..32u32 {
            let r = record(id, 1, 16, 16);
            region
                .insert(r.key.clone(), &r.bitmap, r.clone(), 1, 1)
                .unwrap();
        }
        assert_eq!(region.entries.len(), 32);
        assert_eq!(region.allocator_clones, 0);

        let mut next_id = 32u32;
        for frame in 2..=51u64 {
            for _ in 0..10 {
                let r = record(next_id, 1, 16, 16);
                region
                    .insert(r.key.clone(), &r.bitmap, r.clone(), 1, frame)
                    .unwrap();
                next_id += 1;
            }
        }
        assert_eq!(region.allocator_clones, 0);

        // Pin 25 of the 32 resident 16x16 glyphs (6400 of 8192 texels).
        // A 64x32 request (2048 texels) exceeds the remaining 1792 unpinned texels
        // and must be rejected in O(1) without cloning the allocator.
        let resident_keys: Vec<_> = region
            .entries
            .iter()
            .map(|(_, slot)| slot.key.clone())
            .collect();
        for k in &resident_keys[..25] {
            assert!(region.hit(k, 60).is_some());
        }
        let big = record(next_id, 1, 64, 32);
        assert_eq!(
            region.insert(big.key.clone(), &big.bitmap, big.clone(), 1, 60),
            Err(CacheError::Full)
        );
        assert_eq!(region.allocator_clones, 0);

        // On frame 61 nothing is pinned, so multi-victim eviction clones once and succeeds.
        region
            .insert(big.key.clone(), &big.bitmap, big.clone(), 1, 61)
            .unwrap();
        assert_eq!(region.allocator_clones, 1);
    }

    #[test]
    fn can_fit_distinguishes_transient_and_permanent_full_overflow() {
        let mut pages = Pages::new(64, 1);
        let blocker = record(0, 1, 16, 32);
        pages
            .insert(&blocker.key, &blocker.bitmap, &blocker, 1, 1)
            .unwrap();
        let kept: Vec<_> = (1..=3u32)
            .map(|id| {
                let r = record(id, 1, 16, 32);
                let p = pages.insert(&r.key, &r.bitmap, &r, 1, 1).unwrap();
                (r, p)
            })
            .collect();
        let missing = record(4, 1, 16, 32);
        assert_eq!(
            pages.insert(&missing.key, &missing.bitmap, &missing, 1, 1),
            Err(CacheError::Full)
        );
        // Still blocked on frame 1 while the competing entry is pinned.
        assert!(!pages.can_fit(&missing.key, [16, 32], 1));

        // Frame 2: re-pin only the kept glyphs; the competing blocker is now unpinned.
        for (r, p) in &kept {
            assert!(pages.repin(&r.key, *p, 2));
        }
        assert!(pages.can_fit(&missing.key, [16, 32], 2));
        let placed_missing = pages
            .insert(&missing.key, &missing.bitmap, &missing, 1, 2)
            .unwrap();
        assert_eq!(pages.hit(&blocker.key, 2), None);
        for (r, p) in &kept {
            assert_eq!(pages.hit(&r.key, 2), Some(*p));
        }
        assert_eq!(pages.hit(&missing.key, 2), Some(placed_missing));

        // Permanent overflow: all four slots are pinned by the frame itself.
        let extra = record(5, 1, 16, 32);
        assert_eq!(
            pages.insert(&extra.key, &extra.bitmap, &extra, 1, 2),
            Err(CacheError::Full)
        );
        for (r, p) in &kept {
            assert!(pages.repin(&r.key, *p, 3));
        }
        assert!(pages.repin(&missing.key, placed_missing, 3));
        assert!(!pages.can_fit(&extra.key, [16, 32], 3));
    }

    #[test]
    fn sole_resident_replacement_uses_the_shelf_trial() {
        let mut region = Region::new(128, 0);
        let old = record(1, 1, 128, 8);
        region
            .insert(old.key.clone(), &old.bitmap, old.clone(), 1, 1)
            .unwrap();
        let tall = record(2, 1, 128, 60);
        let placed = region
            .insert(tall.key.clone(), &tall.bitmap, tall.clone(), 1, 2)
            .unwrap();
        assert_eq!(region.entries.len(), 1);
        assert!(!region.entries.contains_key(&old.key));
        assert_eq!(region.entries[&tall.key].placement, placed);
        assert!(placed.origin[1] + u32::from(tall.bitmap.height) <= u32::from(region.height));
        // One clone: the trial runs on a copy. Without it a bitmap that does not fit after all
        // would panic.
        assert_eq!(region.allocator_clones, 1);
    }

    #[test]
    fn can_fit_matches_insert_when_a_hotter_slot_is_the_only_close_fit() {
        let build = || {
            let mut region = Region::new(128, 0);
            let hot = record(1, 1, 40, 40);
            region
                .insert(hot.key.clone(), &hot.bitmap, hot.clone(), 50, 1)
                .unwrap();
            let mut id = 2u32;
            loop {
                let mut probe = region.allocator.clone();
                if probe.allocate(etagere::size2(36, 36)).is_none() {
                    break;
                }
                let filler = record(id, 1, 16, 16);
                region
                    .insert(filler.key.clone(), &filler.bitmap, filler.clone(), 1, 1)
                    .unwrap_or_else(|_| {
                        panic!("filler {id} must pack until 36x36 has no free shelf")
                    });
                id += 1;
                assert!(id < 80, "region never filled");
            }
            assert!(
                region
                    .entries
                    .iter()
                    .any(|(_, slot)| slot.resident.alloc_size == [40, 40]),
                "hot 40x40 stays resident"
            );
            region
        };

        let mut probed = build();
        let before: Vec<_> = probed
            .entries
            .iter()
            .map(|(_, slot)| slot.key.clone())
            .collect();
        let clones_before = probed.allocator_clones;
        assert!(probed.can_fit(36, 36, 2));
        let after: Vec<_> = probed
            .entries
            .iter()
            .map(|(_, slot)| slot.key.clone())
            .collect();
        assert_eq!(before, after, "can_fit must not evict");
        // An answer from any slot that is large enough, here the hot 40x40, would skip the shelf
        // trial. Insert's lowest victim is a colder 16x16, which is not an in-place fit, so the
        // shared plan clones.
        assert!(
            probed.allocator_clones > clones_before,
            "can_fit took the close-fit shortcut"
        );

        let mut region = build();
        let req = record(900, 1, 36, 36);
        let placed = region
            .insert(req.key.clone(), &req.bitmap, req.clone(), 1, 2)
            .expect("insert places the bitmap can_fit accepted");
        assert_eq!(region.entries[&req.key].placement, placed);
    }
}
