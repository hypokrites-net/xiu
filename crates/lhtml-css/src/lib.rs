//! CSS for the page renderer: from CSS1 to today's modules.
//!
//! # What this crate owns
//!
//! - CSS syntax ([`syntax`]: CSS Syntax 3's tokenizer, component values, rules and
//!   declarations).
//! - Selectors ([`selectors`]: Selectors 4 parsing and specificity, and matching through
//!   the [`selectors::Element`] interface, implemented over `lhtml-dom`).
//! - Values and the property registry ([`values`], [`properties`]): every longhand in one
//!   list with its parsing, initial value, inheritance and computed value; shorthands;
//!   custom properties and `var()`. The initial set: display, the box model, colours,
//!   fonts, borders, `text-align`, `white-space`, `visibility`, `opacity`.
//! - Style sheets and media queries ([`stylesheet`], [`media`]).
//! - The UA style sheet slot ([`ua`]: the HTML standard's Rendering section) and the
//!   presentational hints hook ([`hints`]: `bgcolor`, `<font>`, `align`, ... turned into
//!   CSS so old pages draw through the same cascade).
//! - The cascade ([`cascade`]: origins UA, user and author; importance; layers ([`layers`]);
//!   specificity; order; inheritance), producing each element's [`ComputedValues`].
//!
//! # What it must not do
//!
//! - Fetch: `@import`ed and linked sheets are fetched by the engine through
//!   `lhtml-resource` and handed in as text.
//! - Lay out, measure text or paint: computed values stop at what does not need layout;
//!   percentages stay percentages for `lhtml-layout` to resolve.
//! - Run script: [`computed`] writes values and [`cssom`] changes declarations as CSSOM says, for any host.

#![forbid(unsafe_code)]

pub mod animation;
pub mod cascade;
pub mod computed;
pub mod counters;
pub mod cssom;
pub mod hints;
pub mod layers;
pub mod media;
pub mod properties;
pub mod selectors;
pub mod serialize;
pub mod stylesheet;
pub mod supports;
pub mod syntax;
pub mod transform;
pub mod ua;
pub mod values;

pub use cascade::{ColumnMarkers, DetailsContent, StyleMap, Stylist};
pub use counters::{CounterEntry, CounterValues, resolve_counters};
pub use hints::{HtmlPresentationalHints, NoHints, PresentationalHints};
pub use layers::SheetUse;
pub use media::{ColorScheme, InputDevices, MediaContext, Pointer};
pub use properties::{ComputedValues, Counter, CounterList, LonghandId, PropertyDeclaration, ShorthandId};
pub use selectors::{ElementStates, FormStates, ScrollStates, StateSubjects, StateUse};
pub use stylesheet::{MAX_IMAGE_REFERENCES, MAX_IMPORT_REFERENCES, Origin, StyleSheet};
pub use values::{Color, MAX_FONT_SIZE, MAX_LENGTH, Rgba, clamp_length};
