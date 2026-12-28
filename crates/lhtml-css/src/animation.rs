//! CSS animations (css-animations-1, web-animations-1 §4): where in its keyframes an animation is
//! at a time, and what that makes of the properties the keyframes name.
//!
//! `opacity` and the filters are sampled at any time. Every other property is given to the cascade
//! where an animation holds still: before its start or after its end with a fill mode that covers
//! it, paused, and all through a page that is a still. While an animation runs they have a value
//! where it does not move: between two keyframes with the same value, and on a step that is at one
//! of them. Elsewhere they keep the style's own value.

use std::collections::HashMap;
use std::sync::Arc;

use lhtml_dom::{Document, NodeId};

use crate::properties::{
    AnimationDirection, AnimationFillMode, AnimationIterationCount, AnimationPlayState, AnimationTimingFunction,
    ComputedValues, FilterFunction, LonghandId, PropertyDeclaration,
};
use crate::stylesheet::{DeclarationBlock, Importance, Keyframe, PaddingAxis};

/// The time of a page that is a still: every animation that ends has ended, and one that goes on
/// for ever is at the start of a turn.
pub const STILL: f32 = f32::INFINITY;

/// The `@keyframes` in effect, by tree and name ([`crate::layers::keyframes_in_effect`]).
#[derive(Clone, Debug)]
pub struct KeyframesByName<'a> {
    doc: &'a Document,
    /// A tree is told by the host of its shadow root, the document's by `None`.
    rules: HashMap<(Option<NodeId>, &'a str), &'a [Keyframe]>,
}

impl<'a> KeyframesByName<'a> {
    pub fn new(doc: &'a Document, rules: HashMap<(Option<NodeId>, &'a str), &'a [Keyframe]>) -> Self {
        Self { doc, rules }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The keyframes a name stands for that a rule in `tree` says: those of that tree, else those
    /// of the tree its host is in, and so on outwards (css-scoping-1 §3.5, tree-scoped references).
    pub fn find(&self, mut tree: Option<NodeId>, name: &str) -> Option<&'a [Keyframe]> {
        loop {
            if let Some(frames) = self.rules.get(&(tree, name)) {
                return Some(frames);
            }
            tree = self.doc.shadow_host(tree?);
        }
    }

    pub fn of(&self, animation: &Animation<'_>) -> Option<&'a [Keyframe]> {
        self.find(animation.tree, animation.name)
    }
}

/// One entry of an element's `animation` lists.
#[derive(Clone, Debug, PartialEq)]
pub struct Animation<'a> {
    pub name: &'a str,
    /// The tree of the rule that says the name.
    pub tree: Option<NodeId>,
    /// Of one turn, in milliseconds.
    pub duration: f32,
    pub function: &'a AnimationTimingFunction,
    pub iterations: AnimationIterationCount,
    pub direction: AnimationDirection,
    /// In milliseconds. It may be negative.
    pub delay: f32,
    pub play_state: AnimationPlayState,
    pub fill: AnimationFillMode,
}

/// Where an animation that has an effect is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The keyframe offset, from 0 to 1.
    pub at: f32,
    /// Before the start, where a step has not been taken yet.
    pub before: bool,
    /// Whether time does not move it from here, until it starts if it is before its start.
    pub holds: bool,
}

impl ComputedValues {
    /// The element's animations in order: a later one wins. The other lists repeat to the length
    /// of the names' (css-animations-1 §4.1).
    pub fn animations(&self) -> impl Iterator<Item = Animation<'_>> {
        fn nth<T>(list: &[T], index: usize) -> Option<&T> {
            list.get(index.checked_rem(list.len())?)
        }
        self.animation_name.iter().enumerate().filter_map(|(i, name)| {
            Some(Animation {
                name: name.as_deref()?,
                tree: self.animation_tree,
                duration: nth(&self.animation_duration, i).copied().unwrap_or(0.),
                function: nth(&self.animation_timing_function, i).unwrap_or(&AnimationTimingFunction::Ease),
                iterations: nth(&self.animation_iteration_count, i)
                    .copied()
                    .unwrap_or(AnimationIterationCount::Count(1.)),
                direction: nth(&self.animation_direction, i)
                    .copied()
                    .unwrap_or(AnimationDirection::Normal),
                delay: nth(&self.animation_delay, i).copied().unwrap_or(0.),
                play_state: nth(&self.animation_play_state, i)
                    .copied()
                    .unwrap_or(AnimationPlayState::Running),
                fill: nth(&self.animation_fill_mode, i)
                    .copied()
                    .unwrap_or(AnimationFillMode::None),
            })
        })
    }

    /// `opacity` at `now`, in ms since the page was loaded.
    pub fn animated_opacity(&self, keyframes: &KeyframesByName<'_>, now: f32) -> f32 {
        if self.important_opacity {
            return self.opacity;
        }
        self.animated(keyframes, now, self.opacity, |around| {
            let find = |d: &PropertyDeclaration| match d {
                PropertyDeclaration::Opacity(value) => Some(value.clamp(0., 1.)),
                _ => None,
            };
            let (from, to, q) = around.of(find)?;
            Some(move |under: &f32| {
                let (from, to) = (from.unwrap_or(*under), to.unwrap_or(*under));
                (from + (to - from) * q).clamp(0., 1.)
            })
        })
    }

    /// `filter` at `now`.
    pub fn animated_filter(&self, keyframes: &KeyframesByName<'_>, now: f32) -> Vec<FilterFunction> {
        if self.important_filter {
            return self.filter.clone();
        }
        self.animated(keyframes, now, self.filter.clone(), |around| {
            let find = |d: &PropertyDeclaration| match d {
                PropertyDeclaration::Filter(value) => Some(value.clone()),
                _ => None,
            };
            Some(filters(around.of(find)?))
        })
    }

    /// The functions of `backdrop-filter` at `now`.
    pub fn animated_backdrop(&self, keyframes: &KeyframesByName<'_>, now: f32) -> Vec<FilterFunction> {
        if self.important_backdrop_filter {
            return self.backdrop_filter.functions.clone();
        }
        self.animated(keyframes, now, self.backdrop_filter.functions.clone(), |around| {
            let find = |d: &PropertyDeclaration| match d {
                PropertyDeclaration::BackdropFilter(value) if value.reference.is_none() => {
                    Some(value.functions.clone())
                }
                _ => None,
            };
            Some(filters(around.of(find)?))
        })
    }

    /// `value` with the effect of each animation in turn on what the ones before it made.
    fn animated<T, F: FnOnce(&T) -> T>(
        &self,
        keyframes: &KeyframesByName<'_>,
        now: f32,
        mut value: T,
        effect: impl Fn(Around<'_, '_>) -> Option<F>,
    ) -> T {
        for animation in self.animations() {
            if let Some(frames) = keyframes.of(&animation)
                && let Some(place) = animation.place(now)
                && let Some(effect) = effect(Around {
                    frames,
                    place,
                    function: animation.function,
                })
            {
                value = effect(&value);
            }
        }
        value
    }

    /// What the animations add to the cascade at `now`, by their index: it gives the same style for
    /// as long as this is the same.
    pub fn held_animations<'k>(&self, keyframes: &KeyframesByName<'k>, now: f32) -> Vec<(usize, HeldAnimation<'k>)> {
        let held = |animation: Animation<'_>| {
            let frames = keyframes.of(&animation)?;
            let place = animation.place(now)?;
            if place.holds {
                return Some(HeldAnimation::Place(place));
            }
            let resting = held(Around {
                frames,
                place,
                function: animation.function,
            });
            (!resting.is_empty()).then(|| HeldAnimation::Resting(resting.into_iter().map(|held| held.0).collect()))
        };
        self.animations()
            .enumerate()
            .filter_map(|(i, animation)| Some((i, held(animation)?)))
            .collect()
    }
}

/// What one animation adds to the cascade.
#[derive(Clone, Debug, PartialEq)]
pub enum HeldAnimation<'k> {
    /// Time does not move it from this place.
    Place(Place),
    /// It runs, and these values do not move where it is.
    Resting(Vec<&'k PropertyDeclaration>),
}

impl Animation<'_> {
    /// How long it runs in all, in milliseconds: without end when it repeats for ever.
    pub fn length(&self) -> f32 {
        match self.iterations {
            _ if self.duration <= 0. => 0.,
            AnimationIterationCount::Infinite => f32::INFINITY,
            AnimationIterationCount::Count(count) => self.duration * count,
        }
    }

    /// Where the animation is at `now`, or `None` when it has no effect then.
    pub fn place(&self, now: f32) -> Option<Place> {
        let count = match self.iterations {
            AnimationIterationCount::Infinite => f32::INFINITY,
            AnimationIterationCount::Count(count) => count,
        };
        let length = self.length();
        let paused = self.play_state == AnimationPlayState::Paused;
        let local = if paused {
            -self.delay
        } else if now == STILL && length.is_infinite() {
            (-self.delay).max(0.)
        } else {
            now - self.delay
        };
        let before = local < 0.;
        let after = !before && local >= length;
        let (backwards, forwards) = match self.fill {
            AnimationFillMode::None => (false, false),
            AnimationFillMode::Backwards => (true, false),
            AnimationFillMode::Forwards => (false, true),
            AnimationFillMode::Both => (true, true),
        };
        if local.is_nan() || (before && !backwards) || (after && !forwards) {
            return None;
        }
        // In turns. The end of the last one is its end and not the start of the next.
        let turns = if before {
            0.
        } else if after {
            count
        } else {
            local / self.duration
        };
        let (turn, progress) = if turns.is_infinite() {
            (0., 1.)
        } else if after && turns > 0. && turns.fract() == 0. {
            (turns - 1., 1.)
        } else {
            (turns.floor(), turns.fract())
        };
        let odd = turn % 2. == 1.;
        let reversed = match self.direction {
            AnimationDirection::Normal => false,
            AnimationDirection::Reverse => true,
            AnimationDirection::Alternate => odd,
            AnimationDirection::AlternateReverse => !odd,
        };
        Some(Place {
            at: if reversed { 1. - progress } else { progress },
            before,
            holds: before || after || paused || now == STILL,
        })
    }
}

/// The keyframes seen from a place among them.
#[derive(Clone, Copy)]
struct Around<'f, 'a> {
    frames: &'f [Keyframe],
    place: Place,
    function: &'a AnimationTimingFunction,
}

impl<'f> Around<'f, '_> {
    /// The value of the keyframe before and after the place that have one, and how far it is from
    /// the one to the other. No value stands for what the element has without the animation, at the
    /// start and the end. `None` when no keyframe has a value.
    fn of<T: Clone>(&self, find: impl Fn(&'f PropertyDeclaration) -> Option<T>) -> Option<(Option<T>, Option<T>, f32)> {
        let find = |block: &'f DeclarationBlock| {
            let declared = block.declarations.iter().rev();
            declared
                .filter(|(_, importance)| *importance == Importance::Normal)
                .find_map(|(declaration, _)| find(declaration.typed()))
        };
        let at = self.place.at;
        let mut left: (f32, Option<T>, Option<&DeclarationBlock>) = (0., None, None);
        let mut right: (f32, Option<T>) = (1., None);
        let mut found = false;
        for frame in self.frames {
            let Some(value) = find(&frame.block) else { continue };
            found = true;
            for offset in frame.selectors.iter().map(|selector| selector.offset()) {
                if offset <= at && offset >= left.0 {
                    left = (offset, Some(value.clone()), Some(&*frame.block));
                }
                if offset > at && offset <= right.0 {
                    right = (offset, Some(value.clone()));
                }
            }
        }
        if !found {
            return None;
        }
        if left.0 >= 1. {
            return Some((left.1.clone(), left.1, 0.));
        }
        let q = (at - left.0) / (right.0 - left.0);
        let q = if self.place.before && q == 0. {
            0.
        } else {
            left.2.and_then(own_function).unwrap_or(self.function).apply(q)
        };
        Some((left.1, right.1, q))
    }
}

/// The timing function a keyframe has for the way to the next one.
fn own_function(block: &DeclarationBlock) -> Option<&AnimationTimingFunction> {
    block
        .declarations
        .iter()
        .rev()
        .filter(|(_, importance)| *importance == Importance::Normal)
        .find_map(|(declaration, _)| match declaration.typed() {
            PropertyDeclaration::AnimationTimingFunction(list) => list.first(),
            _ => None,
        })
}

type Filters = Vec<FilterFunction>;

fn filters((from, to, q): (Option<Filters>, Option<Filters>, f32)) -> impl FnOnce(&Filters) -> Filters {
    move |under| {
        let (a, b) = (from.as_ref().unwrap_or(under), to.as_ref().unwrap_or(under));
        let mixed: Option<Filters> = (0..a.len().max(b.len()))
            .map(|i| {
                let from = a.get(i).copied().unwrap_or_else(|| b[i].identity());
                let to = b.get(i).copied().unwrap_or_else(|| from.identity());
                from.interpolate(to, q)
            })
            .collect();
        // Lists that do not fit together change at once, halfway.
        match mixed {
            _ if q == 0. => a.clone(),
            Some(mixed) => mixed,
            None => (if q < 0.5 { a } else { b }).clone(),
        }
    }
}

/// A declaration that a keyframe has for an element, with the pair of paddings it is half of.
pub(crate) type Held<'a> = (&'a PropertyDeclaration, Option<PaddingAxis>);

/// The declarations that animations add to the cascade, found once for each place.
pub(crate) struct HeldKeyframes<'a> {
    now: f32,
    keyframes: KeyframesByName<'a>,
    #[allow(clippy::type_complexity)]
    known: HashMap<(*const Keyframe, u32, bool, bool), Vec<(AnimationTimingFunction, Arc<[Held<'a>]>)>>,
}

impl<'a> HeldKeyframes<'a> {
    pub fn new(now: f32, keyframes: KeyframesByName<'a>) -> Self {
        Self {
            now,
            keyframes,
            known: HashMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.keyframes.is_empty()
    }

    /// What the element's animations add, the winners last.
    pub fn of(&mut self, style: &ComputedValues) -> Vec<Held<'a>> {
        let mut out = Vec::new();
        for animation in style.animations() {
            let Some(frames) = self.keyframes.of(&animation) else {
                continue;
            };
            let Some(place) = animation.place(self.now) else {
                continue;
            };
            let key = (frames.as_ptr(), place.at.to_bits(), place.before, place.holds);
            let known = self.known.entry(key).or_default();
            let held = match known.iter().find(|(function, _)| function == animation.function) {
                Some((_, held)) => held.clone(),
                None => {
                    let held: Arc<[Held<'a>]> = held(Around {
                        frames,
                        place,
                        function: animation.function,
                    })
                    .into();
                    known.push((animation.function.clone(), held.clone()));
                    held
                }
            };
            out.extend(held.iter().copied());
        }
        out
    }
}

/// The value of each property that is on a keyframe at a place. One between two keyframes is left
/// out, as only `opacity` and the filters are mixed, unless both have the same value. While time
/// moves the place, one that is at a keyframe for no more than a moment is left out too: it is there
/// for a time only with an easing of steps.
fn held<'f>(around: Around<'f, '_>) -> Vec<Held<'f>> {
    #[derive(PartialEq, Eq, Hash)]
    enum Key<'a> {
        Longhand(LonghandId),
        Custom(&'a str),
    }
    #[derive(Default)]
    struct Sides<'f> {
        left: Option<(f32, Held<'f>, &'f DeclarationBlock)>,
        right: Option<(f32, Held<'f>)>,
    }
    let key = |declaration: &'f PropertyDeclaration| match declaration {
        PropertyDeclaration::Custom(name, _) => Some(Key::Custom(name)),
        // An animation does not change the animations (css-animations-1 §3).
        declaration => declaration
            .id()
            .filter(|id| !id.name().starts_with("animation-"))
            .map(Key::Longhand),
    };
    let at = around.place.at;
    // In the order the keyframes first name the properties.
    let mut places = HashMap::new();
    let mut found: Vec<Sides<'f>> = Vec::new();
    for frame in around.frames {
        let block = &*frame.block;
        // The last keyframe before the place, and the first one after it.
        let offsets = || frame.selectors.iter().map(|selector| selector.offset());
        let before = offsets().filter(|&offset| offset <= at).reduce(f32::max);
        let after = offsets().filter(|&offset| offset > at).reduce(f32::min);
        for (i, (declaration, importance)) in block.declarations.iter().enumerate() {
            let Some(key) = key(declaration) else { continue };
            let place = *places.entry(key).or_insert_with(|| {
                found.push(Sides::default());
                found.len() - 1
            });
            if *importance != Importance::Normal {
                continue;
            }
            let value = (declaration, block.pending_padding_pairs.get(&i).copied());
            let sides = &mut found[place];
            if let Some(offset) = before.filter(|&offset| sides.left.is_none_or(|left| offset >= left.0)) {
                sides.left = Some((offset, value, block));
            }
            if let Some(offset) = after.filter(|&offset| sides.right.is_none_or(|right| offset <= right.0)) {
                sides.right = Some((offset, value));
            }
        }
    }
    found
        .into_iter()
        .filter_map(|Sides { left, right }| {
            let (from, to) = (left.map(|left| left.1), right.map(|right| right.1));
            if from == to {
                return from;
            }
            let start = left.map_or(0., |left| left.0);
            if start >= 1. {
                return from;
            }
            let function = left.and_then(|left| own_function(left.2)).unwrap_or(around.function);
            if !around.place.holds && !function.is_stepped() {
                return None;
            }
            let q = (at - start) / (right.map_or(1., |right| right.0) - start);
            let q = if around.place.before && q == 0. {
                0.
            } else {
                function.apply(q)
            };
            if q == 0. {
                from
            } else if q == 1. {
                to
            } else {
                None
            }
        })
        .collect()
}
