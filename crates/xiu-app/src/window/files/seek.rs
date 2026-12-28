//! What somebody looks for beside a name: a kind, an ending, a size, a time. It is written among the words of the
//! search, `kind:picture size>1mb changed<7d`, and what is no such condition stays a part of the name. Also the groups
//! in which a folder can be shown. Nothing here asks a place: it goes by what the place has told of each thing.
use super::names::{Sort, ending, sort};
use super::source::Entry;
use super::view::Group;

/// The kinds that can be asked for, by their word.
pub(crate) const KINDS: [(&str, &str); 7] = [
    ("folder", "Folders"),
    ("file", "Files of any kind"),
    ("picture", "Pictures"),
    ("text", "Texts"),
    ("page", "Pages"),
    ("program", "Programs"),
    ("link", "Links"),
];

/// What is looked for. Without conditions it is the words alone, as they were typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Wanted {
    /// A part of the name, in small letters.
    pub words: String,
    kind: Option<&'static str>,
    ending: Option<String>,
    /// At least and at most so many bytes.
    least: Option<u64>,
    most: Option<u64>,
    /// Changed at or after, and before, these seconds since 1970.
    from: Option<i64>,
    until: Option<i64>,
}

/// `10`, `10kb`, `1.5mb`, `2gb`: bytes.
pub(crate) fn bytes(words: &str) -> Option<u64> {
    let words = words.trim().to_lowercase();
    let at = words
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(words.len());
    let (number, unit) = words.split_at(at);
    let number: f64 = number.parse().ok()?;
    let times = match unit.trim() {
        "" | "b" => 1.,
        "k" | "kb" => 1024.,
        "m" | "mb" => 1024. * 1024.,
        "g" | "gb" => 1024. * 1024. * 1024.,
        _ => return None,
    };
    let bytes = number * times;
    (bytes.is_finite() && bytes < 1e18).then_some(bytes as u64)
}

/// `7d` is so many days before `now`, `2026-01-31` the beginning of that day at this place.
fn moment(words: &str, now: i64, offset: i64) -> Option<i64> {
    if let Some(days) = words.strip_suffix('d') {
        let days: i64 = days
            .parse()
            .ok()
            .filter(|days| (0..=100_000).contains(days))?;
        return Some(now - days * 86_400);
    }
    let mut parts = words.splitn(3, '-').map(str::parse::<u32>);
    let (year, month, day) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = xiu_core::stamp::days_from_civil(i64::from(year), month, day);
    Some(days * 86_400 - offset)
}

impl Wanted {
    /// From what was typed. `now` in seconds since 1970, `offset` those that this place is before them.
    pub(crate) fn new(typed: &str, now: i64, offset: i64) -> Self {
        let mut wanted = Self::default();
        let mut words = Vec::new();
        for word in typed.split(' ') {
            let small = word.to_lowercase();
            let taken = if let Some(kind) = small.strip_prefix("kind:") {
                let known = KINDS.iter().find(|(name, _)| *name == kind);
                wanted.kind = known.map(|(name, _)| *name).or(wanted.kind);
                known.is_some()
            } else if let Some(end) = small.strip_prefix("ending:") {
                let end = end.trim_start_matches('.');
                wanted.ending = Some(end.to_owned()).filter(|end| !end.is_empty());
                wanted.ending.is_some()
            } else if let Some(size) = small.strip_prefix("size>") {
                let size = bytes(size);
                wanted.least = size.or(wanted.least);
                size.is_some()
            } else if let Some(size) = small.strip_prefix("size<") {
                let size = bytes(size);
                wanted.most = size.or(wanted.most);
                size.is_some()
            } else if let Some(when) = small.strip_prefix("changed<") {
                // Less than so long ago, or before that day.
                let at = moment(when, now, offset);
                match when.ends_with('d') {
                    true => wanted.from = at.or(wanted.from),
                    false => wanted.until = at.or(wanted.until),
                }
                at.is_some()
            } else if let Some(when) = small.strip_prefix("changed>") {
                let at = moment(when, now, offset);
                match when.ends_with('d') {
                    true => wanted.until = at.or(wanted.until),
                    // After that day: from the next one on.
                    false => wanted.from = at.map(|at| at + 86_400).or(wanted.from),
                }
                at.is_some()
            } else {
                false
            };
            if !taken {
                words.push(word);
            }
        }
        wanted.words = words.join(" ").trim().to_lowercase();
        wanted
    }

    /// Nothing is asked: everything is taken.
    pub(crate) fn is_empty(&self) -> bool {
        self.words.is_empty() && !self.has_conditions()
    }

    pub(crate) fn has_conditions(&self) -> bool {
        self.kind.is_some()
            || self.ending.is_some()
            || self.least.is_some()
            || self.most.is_some()
            || self.from.is_some()
            || self.until.is_some()
    }

    /// Whether this is looked for. What a place does not tell of a thing cannot be what was asked for.
    pub(crate) fn takes(&self, entry: &Entry) -> bool {
        if !self.words.is_empty() {
            let name = String::from_utf8_lossy(&entry.name).to_lowercase();
            if !name.contains(&self.words) {
                return false;
            }
        }
        if !self.has_conditions() {
            return true;
        }
        let kind = sort(entry);
        let fits = match self.kind {
            None => true,
            Some("folder") => kind == Sort::Folder,
            Some("file") => !matches!(kind, Sort::Folder | Sort::Link | Sort::Other),
            Some("picture") => kind == Sort::Picture,
            Some("text") => kind == Sort::Text,
            Some("page") => kind == Sort::Page,
            Some("program") => kind == Sort::Program,
            Some(_) => kind == Sort::Link,
        };
        let ends = self
            .ending
            .as_ref()
            .is_none_or(|end| kind != Sort::Folder && ending(&entry.name) == *end);
        let large = self
            .least
            .is_none_or(|least| entry.size.is_some_and(|s| s >= least))
            && self
                .most
                .is_none_or(|most| entry.size.is_some_and(|s| s <= most));
        let then = self
            .from
            .is_none_or(|from| entry.time.is_some_and(|t| t >= from))
            && self
                .until
                .is_none_or(|until| entry.time.is_some_and(|t| t < until));
        fits && ends && large && then
    }
}

/// The group of a thing: its place among the groups and the heading of it. `today` is the number of this day at this
/// place, `offset` the seconds that the place is before the time of the thing.
pub(crate) fn group_of(
    entry: &Entry,
    group: Group,
    today: i64,
    offset: impl Fn(i64) -> i64,
) -> (u8, &'static str) {
    match group {
        Group::None => (0, ""),
        Group::Kind => match sort(entry) {
            Sort::Folder => (0, "Folders"),
            Sort::Picture => (1, "Pictures"),
            Sort::Text => (2, "Texts"),
            Sort::Page => (3, "Pages"),
            Sort::Program => (4, "Programs"),
            Sort::File => (5, "Other files"),
            Sort::Link => (6, "Links"),
            Sort::Other => (7, "Devices"),
        },
        Group::Time => {
            let Some(time) = entry.time else {
                return (9, "No date told");
            };
            let day = time.saturating_add(offset(time)).div_euclid(86_400);
            match today - day {
                i64::MIN..=0 => (0, "Today"),
                1 => (1, "Yesterday"),
                2..=7 => (2, "The last 7 days"),
                8..=30 => (3, "The last 30 days"),
                31..=365 => (4, "The last 12 months"),
                _ => (5, "Older"),
            }
        }
        Group::Size => match entry.size {
            None => (9, "No size told"),
            Some(0) => (6, "Empty"),
            Some(size) if size >= 1 << 30 => (0, "1 GB and more"),
            Some(size) if size >= 100 << 20 => (1, "100 MB to 1 GB"),
            Some(size) if size >= 1 << 20 => (2, "1 MB to 100 MB"),
            Some(size) if size >= 100 << 10 => (3, "100 KB to 1 MB"),
            Some(_) => (4, "Up to 100 KB"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::source::Kind;
    use super::*;

    const NOW: i64 = 1_766_620_800;

    fn entry(name: &str, kind: Kind, size: Option<u64>, time: Option<i64>) -> Entry {
        Entry {
            name: name.into(),
            kind,
            size,
            time,
            rights: None,
            hidden: false,
        }
    }

    fn file(name: &str, size: u64, ago_days: i64) -> Entry {
        let time = NOW - ago_days * 86_400;
        entry(name, Kind::File, Some(size), Some(time))
    }

    #[test]
    fn words_without_a_condition_are_a_part_of_the_name_as_before() {
        for typed in [
            "plan of",
            "a:b",
            "size>big",
            "kind:nothing",
            "changed<soon",
            "x  y",
        ] {
            let wanted = Wanted::new(typed, NOW, 0);
            assert!(!wanted.has_conditions(), "{typed}");
            assert_eq!(wanted.words, typed.to_lowercase());
        }
        let wanted = Wanted::new("Plan Of", NOW, 0);
        assert!(wanted.takes(&file("the plan of it.txt", 1, 0)));
        assert!(!wanted.takes(&file("plan-of.txt", 1, 0)));
        assert!(Wanted::new("  ", NOW, 0).is_empty());
    }

    #[test]
    fn a_condition_takes_only_what_the_place_told_to_be_so() {
        let takes = |typed: &str, entry: &Entry| Wanted::new(typed, NOW, 0).takes(entry);
        let picture = file("Sunset.PNG", 3 << 20, 3);
        let folder = entry("sunset", Kind::Folder, None, None);
        for (typed, of_picture, of_folder) in [
            ("kind:picture", true, false),
            ("kind:folder", false, true),
            ("kind:file", true, false),
            ("sun kind:picture", true, false),
            ("moon kind:picture", false, false),
            ("ending:png", true, false),
            ("ending:.PNG", true, false),
            ("ending:jpg", false, false),
            ("size>1mb", true, false),
            ("size>3mb", true, false),
            ("size>4mb", false, false),
            ("size<4mb size>2mb", true, false),
            ("size<1kb", false, false),
            ("changed<7d", true, false),
            ("changed<2d", false, false),
            ("changed>2d", true, false),
            ("changed>7d", false, false),
            ("sun", true, true),
        ] {
            assert_eq!(takes(typed, &picture), of_picture, "{typed}");
            assert_eq!(takes(typed, &folder), of_folder, "{typed} of a folder");
        }
        // A folder has no ending, whatever its name looks like.
        let dotted = entry("scans.png", Kind::Folder, None, None);
        assert!(!takes("ending:png", &dotted) && takes("scans kind:folder", &dotted));
        // A day is the day of this place: from its first second to its last.
        let noon = entry("a", Kind::File, Some(1), Some(1_767_268_800));
        assert!(takes("changed>2025-12-31 changed<2026-01-02", &noon));
        assert!(!takes("changed>2026-01-01", &noon) && !takes("changed<2026-01-01", &noon));
        let east = Wanted::new("changed<2026-01-02", NOW, 13 * 3600);
        assert!(
            !east.takes(&noon),
            "there it is the second of January already"
        );
        assert_eq!(bytes("1.5kb"), Some(1536));
        for odd in ["", "kb", "1tb", "-1", "1e400", "99999999999gb"] {
            assert_eq!(bytes(odd), None, "{odd}");
        }
    }

    #[test]
    fn every_thing_has_one_group_and_the_groups_have_an_order() {
        let today = NOW.div_euclid(86_400);
        let of = |entry: &Entry, group| group_of(entry, group, today, |_| 0).1;
        let picture = file("a.png", 3 << 20, 3);
        assert_eq!(of(&picture, Group::Kind), "Pictures");
        assert_eq!(of(&picture, Group::Time), "The last 7 days");
        assert_eq!(of(&picture, Group::Size), "1 MB to 100 MB");
        assert_eq!(of(&picture, Group::None), "");
        let folder = entry("a", Kind::Folder, None, None);
        assert_eq!(of(&folder, Group::Kind), "Folders");
        assert_eq!(of(&folder, Group::Time), "No date told");
        assert_eq!(of(&folder, Group::Size), "No size told");
        for (ago, words) in [
            (-2, "Today"),
            (0, "Today"),
            (1, "Yesterday"),
            (7, "The last 7 days"),
            (8, "The last 30 days"),
            (31, "The last 12 months"),
            (366, "Older"),
        ] {
            assert_eq!(of(&file("a", 1, ago), Group::Time), words, "{ago}");
        }
        // The hour of the place decides the day.
        let late = entry("a", Kind::File, None, Some(NOW - 3600));
        assert_eq!(group_of(&late, Group::Time, today, |_| 0).1, "Yesterday");
        assert_eq!(group_of(&late, Group::Time, today, |_| 7200).1, "Today");
        for (size, words) in [
            (0, "Empty"),
            (1, "Up to 100 KB"),
            (100 << 10, "100 KB to 1 MB"),
            (1 << 30, "1 GB and more"),
        ] {
            assert_eq!(of(&file("a", size, 0), Group::Size), words);
        }
        let ranks: Vec<u8> = [1u64 << 30, 100 << 20, 1 << 20, 100 << 10, 1, 0]
            .map(|size| group_of(&file("a", size, 0), Group::Size, today, |_| 0).0)
            .to_vec();
        assert!(ranks.is_sorted(), "{ranks:?}");
    }
}
