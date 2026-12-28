//! The tracks of one axis of a grid and their sizes (css-grid-2 §12).
use super::{A, ORIGIN, Slot, flex};
use lhtml_css::properties::{GridLine, GridTrack, TrackBreadth};
use lhtml_css::values::ComputedLength;

pub(super) type Breadth = TrackBreadth<f32>;

/// A track whose lengths are known. A percentage without a basis is `auto`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Track {
    pub min: Breadth,
    pub max: Breadth,
    /// The argument of `fit-content()`, whose maximum is `max-content` up to here.
    cap: f32,
}

impl Track {
    pub const AUTO: Self = Self {
        min: Breadth::Auto,
        max: Breadth::Auto,
        cap: f32::INFINITY,
    };

    pub fn new(track: GridTrack, basis: Option<f32>) -> Self {
        let mut cap = f32::INFINITY;
        let known = |length| match length {
            ComputedLength::Px(_) => Some(length.resolve(None)),
            _ => basis.map(|_| length.resolve(basis)),
        };
        let breadth = |breadth| match breadth {
            TrackBreadth::Length(length) => known(length).map_or(Breadth::Auto, Breadth::Length),
            TrackBreadth::Fr(factor) => Breadth::Fr(factor),
            TrackBreadth::Auto => Breadth::Auto,
            TrackBreadth::MinContent => Breadth::MinContent,
            TrackBreadth::MaxContent => Breadth::MaxContent,
        };
        let (min, max) = match track {
            GridTrack::MinMax(min, max) => (breadth(min), breadth(max)),
            GridTrack::FitContent(limit) => {
                cap = known(limit).unwrap_or(cap);
                (Breadth::Auto, Breadth::MaxContent)
            }
        };
        // A maximum below the minimum is ignored.
        let max = match (min, max) {
            (Breadth::Length(low), Breadth::Length(high)) if high < low => min,
            _ => max,
        };
        Self { min, max, cap }
    }

    /// The flex factor of a flexible track.
    pub fn factor(self) -> Option<f32> {
        match self.max {
            Breadth::Fr(factor) => Some(factor),
            _ => None,
        }
    }

    /// The length that counts for `auto-fill` (css-grid-2 §7.2.3.2): the maximum if it is one,
    /// or else the minimum.
    pub fn length(self) -> Option<f32> {
        match (self.min, self.max) {
            (_, Breadth::Length(size)) | (Breadth::Length(size), _) => Some(size),
            _ => None,
        }
    }

    /// Whether the size is known before any item or free space is looked at.
    pub fn is_fixed(self) -> bool {
        matches!(self.min, Breadth::Length(_)) && self.min == self.max
    }

    /// Whether the track takes a share of the space that is left (§12.8).
    fn stretches(self) -> bool {
        self.max == Breadth::Auto
    }

    /// Whether items in the track have a say in its size.
    pub fn is_intrinsic(self) -> bool {
        !matches!(self.min, Breadth::Length(_)) || self.max_is_intrinsic()
    }

    fn max_is_intrinsic(self) -> bool {
        !matches!(self.max, Breadth::Length(_) | Breadth::Fr(_))
    }
}

/// An item's minimum, min-content and max-content contributions to the tracks it spans.
pub(super) type Contribution = (Slot, f32, f32, f32);

/// The space the tracks are sized for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum TrackSizing {
    /// A min-content constraint: no free space.
    MinContent,
    /// A max-content constraint: as much space as the tracks ask for.
    MaxContent,
    /// The axis' own basis. Without one the free space is indefinite.
    Layout,
}

/// The steps of §12.5 for the items of one span.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Minimum,
    MinContent,
    /// Only under a max-content constraint.
    LimitedMaxContent,
    MaxContent,
    MinContentLimit,
    MaxContentLimit,
}

#[derive(Clone)]
pub(super) struct Axis {
    /// The largest size of 1fr that an item asks for in indefinite space.
    intrinsic_fraction: f32,
    /// Flexible tracks stay at their base sizes, as under a min-content constraint.
    rigid: bool,
    pub tracks: Vec<Track>,
    pub sizes: Vec<f32>,
    pub offsets: Vec<f32>,
    pub gap: f32,
    pub basis: Option<f32>,
    /// The lines at which `auto-fit` collapsed tracks. No item lies across them.
    pub collapsed: Vec<usize>,
}

/// Shares `space` among tracks with `room` and weight, freezing each one that is full. What is
/// left when all are full is returned.
fn share(space: f32, room: &[f32], weights: Option<&[f32]>, grown: &mut [f32]) -> f32 {
    // In the order in which they fill up.
    let weight = |i: usize| weights.map_or(1., |w| w[i]);
    let mut order: Vec<_> = (0..room.len()).filter(|&i| room[i] > 0. && weight(i) > 0.).collect();
    if order.iter().any(|&i| room[i].is_finite()) {
        order.sort_by(|&a, &b| (room[a] / weight(a)).total_cmp(&(room[b] / weight(b))));
    }
    let mut remaining_weights = Vec::new();
    if weights.is_some() {
        remaining_weights.extend(order.iter().rev().scan(0., |sum, &i| {
            *sum += weight(i);
            Some(*sum)
        }));
    }
    let mut left = space;
    for (at, &i) in order.iter().enumerate() {
        let remaining = order.len() - at;
        let rest = remaining_weights
            .get(remaining - 1)
            .copied()
            .unwrap_or(remaining as f32);
        let part = (left * weight(i) / rest).min(room[i]);
        grown[i] += part;
        left -= part;
    }
    // Rounding is no space.
    if left > space.abs() * 1e-6 { left } else { 0. }
}

impl Axis {
    pub fn new(
        template: &[GridTrack],
        implicit: &[GridTrack],
        before: usize,
        count: usize,
        gap: f32,
        basis: Option<f32>,
    ) -> Self {
        let implicit = if implicit.is_empty() {
            &[GridTrack::AUTO]
        } else {
            implicit
        };
        let tracks: Vec<_> = (0..count)
            .map(|i| {
                let track = if i < before {
                    implicit[implicit.len() - 1 - (before - i - 1) % implicit.len()]
                } else if let Some(track) = template.get(i - before) {
                    *track
                } else {
                    implicit[(i - before - template.len()) % implicit.len()]
                };
                Track::new(track, basis)
            })
            .collect();
        let sizes = tracks.iter().map(|track| match track.min {
            Breadth::Length(size) => size,
            _ => 0.,
        });
        Self {
            intrinsic_fraction: 0.,
            rigid: false,
            sizes: sizes.collect(),
            tracks,
            gap,
            basis,
            offsets: Vec::new(),
            collapsed: Vec::new(),
        }
    }

    pub fn is_flexible(&self, slot: Slot) -> bool {
        slot.range().any(|i| self.tracks[i].factor().is_some())
    }

    fn gaps(&self, slot: Slot) -> f32 {
        self.gap * (slot.span - 1) as f32
    }

    /// The most that tracks with fixed maximums give an item. It limits the item's content-based
    /// automatic minimum size (§6.6).
    pub fn fixed_maximum(&self, slot: Slot) -> Option<f32> {
        let sizes = slot.range().map(|i| match self.tracks[i].max {
            Breadth::Length(max) => Some(max),
            _ => None,
        });
        Some(sizes.sum::<Option<f32>>()? + self.gaps(slot))
    }

    /// The same with the arguments of `fit-content()`, for the limited contributions of §12.5.
    fn limit(&self, slot: Slot) -> f32 {
        let sizes = slot.range().map(|i| match self.tracks[i].max {
            Breadth::Length(max) => max,
            _ => self.tracks[i].cap,
        });
        sizes.sum::<f32>() + self.gaps(slot)
    }

    /// §12.5 and §12.6: intrinsic sizes from the items, then maximised tracks. [`Self::finish`]
    /// has the steps that follow.
    pub fn size(&mut self, items: &mut [Contribution], sizing: TrackSizing) {
        let across = |slot: &Slot| {
            let range = slot.range();
            self.collapsed
                .iter()
                .any(|&line| range.start < line && line < range.end)
        };
        // Positions across collapsed tracks do not count.
        items.sort_by_cached_key(|(slot, ..)| across(slot));
        let at = items.partition_point(|(slot, ..)| !across(slot));
        let items = &mut items[..at];
        // Items across flexible tracks come last, all together.
        items.sort_by_cached_key(|(slot, ..)| (self.is_flexible(*slot), slot.span));
        let at = items.partition_point(|(slot, ..)| !self.is_flexible(*slot));
        let (rigid, flexible) = items.split_at(at);
        let mut limits: Vec<_> = self
            .tracks
            .iter()
            .zip(&self.sizes)
            .map(|(track, &base)| match track.max {
                Breadth::Length(max) => max.max(base),
                _ => f32::INFINITY,
            })
            .collect();
        for group in rigid.chunk_by(|a, b| a.0.span == b.0.span) {
            self.accommodate(group, sizing, false, &mut limits);
        }
        if !flexible.is_empty() {
            self.accommodate(flexible, sizing, true, &mut limits);
        }
        for (limit, &base) in limits.iter_mut().zip(&self.sizes) {
            if limit.is_infinite() {
                *limit = base;
            }
        }
        let space = match sizing {
            TrackSizing::MinContent => 0.,
            TrackSizing::Layout if self.basis.is_some() => self.free_space(),
            _ => f32::INFINITY,
        };
        if space.is_infinite() {
            self.sizes = limits;
        } else if space > 0. {
            let room: Vec<_> = limits
                .iter()
                .zip(&self.sizes)
                .map(|(limit, size)| limit - size)
                .collect();
            share(space, &room, None, &mut self.sizes);
        }
        self.rigid = sizing == TrackSizing::MinContent;
        if self.basis.is_none() && !self.rigid {
            for &(slot, _, _, max_content) in flexible {
                let mut space = max_content - self.gaps(slot);
                let mut factors = 0f32;
                for i in slot.range() {
                    match self.tracks[i].factor() {
                        Some(factor) if factor > 0. => factors += factor,
                        _ => space -= self.sizes[i],
                    }
                }
                if factors > 0. {
                    self.intrinsic_fraction = self.intrinsic_fraction.max(space / factors.max(1.));
                }
            }
        }
    }

    /// Steps 2 to 4 of §12.5 for items that share a span, or that all cross flexible tracks.
    fn accommodate(&mut self, group: &[Contribution], sizing: TrackSizing, flexible: bool, limits: &mut [f32]) {
        // Tracks that got their growth limit from the min-content contributions of this group.
        let mut growable = vec![false; self.tracks.len()];
        for phase in [
            Phase::Minimum,
            Phase::MinContent,
            Phase::LimitedMaxContent,
            Phase::MaxContent,
            Phase::MinContentLimit,
            Phase::MaxContentLimit,
        ] {
            let growth = matches!(phase, Phase::MinContentLimit | Phase::MaxContentLimit);
            let affects = |i: usize| {
                let Track { min, max, .. } = self.tracks[i];
                if flexible && !matches!(max, Breadth::Fr(_)) {
                    return false;
                }
                match phase {
                    Phase::Minimum => !matches!(min, Breadth::Length(_)),
                    Phase::MinContent => matches!(min, Breadth::MinContent | Breadth::MaxContent),
                    Phase::LimitedMaxContent => {
                        sizing == TrackSizing::MaxContent && matches!(min, Breadth::Auto | Breadth::MaxContent)
                    }
                    Phase::MaxContent => min == Breadth::MaxContent,
                    Phase::MinContentLimit => self.tracks[i].max_is_intrinsic(),
                    Phase::MaxContentLimit => matches!(max, Breadth::Auto | Breadth::MaxContent),
                }
            };
            // The increase planned for each track the group affects.
            let mut planned = vec![None::<f32>; self.tracks.len()];
            for &(slot, minimum, min_content, max_content) in group {
                let affected: Vec<_> = slot.range().map(affects).collect();
                if !affected.contains(&true) {
                    continue;
                }
                let limited = |size: f32| size.min(self.limit(slot)).max(minimum);
                let contribution = match phase {
                    Phase::Minimum if sizing != TrackSizing::Layout => limited(min_content),
                    Phase::Minimum => minimum,
                    Phase::MinContent | Phase::MinContentLimit => min_content,
                    Phase::LimitedMaxContent => limited(max_content),
                    Phase::MaxContent | Phase::MaxContentLimit => max_content,
                };
                let size = |i: usize| {
                    if growth && limits[i].is_finite() {
                        limits[i]
                    } else {
                        self.sizes[i]
                    }
                };
                let space = contribution - slot.range().map(size).sum::<f32>() - self.gaps(slot);
                let grown = if space > 0. {
                    self.distribute(slot, space, phase, flexible, &affected, limits, &growable)
                } else {
                    vec![0.; slot.span]
                };
                for ((i, grown), affected) in slot.range().zip(grown).zip(affected) {
                    if affected || grown > 0. {
                        planned[i] = Some(planned[i].unwrap_or(0.).max(grown));
                    }
                }
            }
            for (i, planned) in planned.into_iter().enumerate() {
                let Some(planned) = planned else { continue };
                if !growth {
                    self.sizes[i] += planned;
                } else if limits[i].is_finite() {
                    limits[i] += planned;
                } else {
                    limits[i] = self.sizes[i] + planned;
                    growable[i] = phase == Phase::MinContentLimit;
                }
            }
            for (limit, &base) in limits.iter_mut().zip(&self.sizes) {
                *limit = limit.max(base);
            }
        }
    }

    /// §12.5.1: what each track of `slot` gets of the space that an item needs.
    #[expect(clippy::too_many_arguments, reason = "the state of one step of the standard")]
    fn distribute(
        &self,
        slot: Slot,
        space: f32,
        phase: Phase,
        flexible: bool,
        affected: &[bool],
        limits: &[f32],
        growable: &[bool],
    ) -> Vec<f32> {
        let growth = matches!(phase, Phase::MinContentLimit | Phase::MaxContentLimit);
        let mut grown = vec![0.; slot.span];
        let factors: Vec<_> = slot.range().map(|i| self.tracks[i].factor().unwrap_or(0.)).collect();
        let weights = (flexible && factors.iter().sum::<f32>() > 0.).then_some(&factors[..]);
        // How far a track is from its limit, and from the argument of its `fit-content()`.
        let rooms = |grown: &[f32], only: &dyn Fn(usize) -> bool, beyond: bool| -> Vec<f32> {
            let room = |(at, i): (usize, usize)| {
                if !only(at) {
                    return 0.;
                }
                let track = self.tracks[i];
                let (size, limit) = match (growth, beyond) {
                    (true, _) if limits[i].is_infinite() => (self.sizes[i], f32::INFINITY),
                    (true, false) if !growable[i] => return 0.,
                    (true, _) => (limits[i], f32::INFINITY),
                    (false, false) => (self.sizes[i], limits[i]),
                    (false, true) => (self.sizes[i], f32::INFINITY),
                };
                (limit.min(track.cap) - size - grown[at]).max(0.)
            };
            slot.range().enumerate().map(room).collect()
        };
        let mut left = share(space, &rooms(&grown, &|at| affected[at], false), weights, &mut grown);
        // CSS Grid 2 §12.5.1: other tracks can help up to an established
        // growth limit. An unresolved intrinsic growth limit is still
        // provisional, even if the track has a fit-content() cap.
        if left > 0. && !growth && !flexible {
            let first = slot.range().start;
            let other = |at: usize| !affected[at] && limits[first + at].is_finite();
            left = share(left, &rooms(&grown, &other, false), None, &mut grown);
        }
        if left > 0. {
            // Beyond the limits, if possible in tracks that have an intrinsic maximum.
            let first = slot.range().start;
            let willing = |at: usize| {
                let track = self.tracks[first + at];
                affected[at]
                    && if matches!(phase, Phase::LimitedMaxContent | Phase::MaxContent) {
                        matches!(track.max, Breadth::Auto | Breadth::MaxContent)
                    } else {
                        track.max_is_intrinsic()
                    }
            };
            left = share(left, &rooms(&grown, &willing, true), weights, &mut grown);
            if left > 0. && !growth {
                let room: Vec<_> = affected
                    .iter()
                    .map(|&affected| if affected { f32::INFINITY } else { 0. })
                    .collect();
                share(left, &room, weights, &mut grown);
            }
        }
        grown
    }

    pub fn extent(&self, slot: Slot) -> f32 {
        (self.sizes[slot.range()].iter().sum::<f32>() + self.gaps(slot)).max(0.)
    }

    pub fn fixed_extent(&self, slot: Slot) -> Option<f32> {
        slot.range()
            .all(|i| self.tracks[i].is_fixed())
            .then(|| self.extent(slot))
    }

    /// The extent of a slot whose tracks are fixed, or have been given their final sizes.
    pub fn known_extent(&self, slot: Slot) -> Option<f32> {
        if self.offsets.is_empty() {
            self.fixed_extent(slot)
        } else {
            Some(self.extent(slot))
        }
    }

    /// The tracks with the sizes that a definite space alone gives them (§12.1: what an item is
    /// measured against in the other axis): the fractions of flexible tracks beside fixed ones,
    /// or all of the space where the only track takes it. Others are left as they are.
    pub fn settled(mut self, alignment: A) -> Self {
        let sole = self.tracks.len() == 1 && self.tracks[0].stretches() && matches!(alignment, A::Normal | A::Stretch);
        let flexible = self.tracks.iter().any(|track| track.factor().is_some())
            && self
                .tracks
                .iter()
                .all(|track| track.is_fixed() || track.factor().is_some());
        if self.basis.is_some() && (sole || flexible) {
            self.size(&mut [], TrackSizing::Layout);
            self.finish(alignment);
        }
        self
    }

    // Out-of-flow items cannot create implicit tracks. Missing lines
    // fall back to the corresponding edge of the static-position rectangle.
    pub fn static_area(
        &self,
        slot: Slot,
        before: usize,
        available: f32,
        pad: (f32, f32),
        a: &GridLine,
        b: &GridLine,
    ) -> (f32, f32) {
        let Some(raw) = slot.start else {
            return (-pad.0, available + pad.0 + pad.1);
        };
        let origin = ORIGIN - before;
        // The final line is valid as a start, and the first as an end.
        let start = raw.checked_sub(origin).and_then(|i| {
            if i == 0 && self.sizes.is_empty() {
                Some(0.)
            } else if i == self.sizes.len() {
                Some(self.offsets.last()? + self.sizes.last()?)
            } else {
                self.offsets.get(i).copied()
            }
        });
        let end = (raw + slot.span).checked_sub(origin).and_then(|i| {
            if i == 0 {
                Some(self.offsets.first().copied().unwrap_or_default())
            } else {
                Some(self.offsets.get(i - 1)? + self.sizes.get(i - 1)?)
            }
        });
        let lo = start.filter(|_| !matches!(a, GridLine::Auto)).unwrap_or(-pad.0);
        let hi = end
            .filter(|_| !matches!(b, GridLine::Auto))
            .unwrap_or(available + pad.1);
        (lo, (hi - lo).max(0.))
    }

    fn free_space(&self) -> f32 {
        let gaps = self.gap * self.sizes.len().saturating_sub(1) as f32;
        (self.basis.unwrap_or(0.) - gaps - self.sizes.iter().sum::<f32>()).max(0.)
    }

    /// §12.7, §12.8 and §10.5: flexible tracks, stretched `auto` tracks and the place of each
    /// track. Gives the extent of all of them.
    pub fn finish(&mut self, alignment: A) -> f32 {
        let mut fraction = self.intrinsic_fraction;
        let mut flexible = Vec::new();
        let stretched = self.tracks.iter().filter(|track| track.stretches()).count();
        for (track, &size) in self.tracks.iter().zip(&self.sizes) {
            if let Some(factor) = track.factor().filter(|&factor| factor > 0.) {
                flexible.push((size, factor));
                fraction = fraction.max(size / factor.max(1.));
            }
        }
        if self.basis.is_some() && !flexible.is_empty() {
            // Freeze tracks in descending base/factor order. Each restart
            // removes one base and its factor from the available space.
            flexible.sort_by(|(a, x), (b, y)| (b / y).total_cmp(&(a / x)));
            let mut space = self.free_space() + flexible.iter().map(|p| p.0).sum::<f32>();
            let mut weights = flexible.iter().map(|p| p.1).sum::<f32>();
            for (base, weight) in flexible {
                fraction = space / weights.max(1.);
                if weight * fraction >= base {
                    break;
                }
                space -= base;
                weights -= weight;
            }
        }
        for (track, size) in self.tracks.iter().zip(&mut self.sizes) {
            if let Some(factor) = track.factor().filter(|_| !self.rigid) {
                *size = size.max(factor * fraction);
            }
        }
        // CSS Grid §10.5: distribute the space left after flexible sizing
        // across all tracks, including implicit ones. A flex sum below one
        // can leave space unused. Preserve negative space for unsafe offsets.
        let remaining = self.basis.map_or(0., |basis| {
            basis - self.sizes.iter().sum::<f32>() - self.gap * self.sizes.len().saturating_sub(1) as f32
        });
        // Positional alignment keeps auto tracks at their intrinsic size.
        // FlexStart is also the computed initial justify-content value.
        let stretch = matches!(alignment, A::Stretch | A::Normal | A::FlexStart);
        let (mut pos, extra) = flex::distribute(alignment, remaining, self.tracks.len(), false, false);
        self.gap += extra;
        for (track, size) in self.tracks.iter().zip(&mut self.sizes) {
            self.offsets.push(pos);
            if stretch && track.stretches() {
                *size += remaining.max(0.) / stretched as f32;
            }
            pos += *size + self.gap;
        }
        (pos - self.gap).max(0.)
    }
}
