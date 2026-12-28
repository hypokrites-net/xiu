//! How somebody looks at folders, as the settings keep it beside the favourites. Of a folder that is looked at in a way
//! of its own only a number is kept, from which its name cannot be read.
use super::explorer::{Common, KeptSearch, SEARCH_WORDS, SEARCHES};
use super::places::{places, words as place_words};
use super::view::{By, Group, Look, Manner};

/// So many folders have a way of their own.
const MOST: usize = 200;
/// The settings take a little more. With many favourites fewer folders have a way of their own.
const LONGEST: usize = 11_000;

/// The number of a folder. It is the same in every version.
pub(crate) fn number(address: &str, path: &[u8]) -> u64 {
    let all = address.bytes().chain([0]).chain(path.iter().copied());
    all.fold(0xcbf2_9ce4_8422_2325, |sum, byte| {
        (sum ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn code(how: Manner) -> String {
    let look = how.look as u8;
    let by = how.by as u8;
    let (down, first) = (u8::from(how.down), u8::from(how.folders_first));
    let code = format!("{look}{by}{down}{first}{}", how.big);
    // A folder without groups is kept as every version has kept it.
    match how.group {
        Group::None => code,
        group => format!("{code}{}", group as u8),
    }
}

fn manner(code: &str) -> Option<Manner> {
    let digits: Vec<u8> = code.bytes().map(|b| b.wrapping_sub(b'0')).collect();
    let (digits, group) = match digits[..] {
        [.., group] if digits.len() == 6 => (&digits[..5], group),
        _ => (&digits[..], 0),
    };
    let [look, by, down @ 0..=1, first @ 0..=1, big @ 0..=2] = digits[..] else {
        return None;
    };
    let looks = [Look::Icons, Look::List, Look::Columns, Look::Gallery];
    let bys = [
        By::Name,
        By::Time,
        By::Size,
        By::Kind,
        By::Ending,
        By::Rights,
    ];
    let groups = [Group::None, Group::Kind, Group::Time, Group::Size];
    Some(Manner {
        look: *looks.get(usize::from(look))?,
        by: *bys.get(usize::from(by))?,
        down: down == 1,
        folders_first: first == 1,
        big,
        group: *groups.get(usize::from(group))?,
    })
}

/// Bytes as letters that every kept word can have.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(words: &str) -> Option<Vec<u8>> {
    let pairs = words.as_bytes().chunks(2).map(|pair| {
        let pair = std::str::from_utf8(pair).ok().filter(|p| p.len() == 2)?;
        u8::from_str_radix(pair, 16).ok()
    });
    pairs.collect()
}

fn search(word: &str) -> Option<KeptSearch> {
    let mut parts = word.split(':').map(unhex);
    let (address, path, words) = (parts.next()??, parts.next()??, parts.next()??);
    let kept = KeptSearch {
        address: String::from_utf8(address).ok()?,
        path,
        words: String::from_utf8(words).ok()?,
    };
    let fits = !kept.words.trim().is_empty() && kept.words.chars().count() <= SEARCH_WORDS;
    (fits && parts.next().is_none()).then_some(kept)
}

impl Common {
    /// Keeps the way in which this folder is looked at.
    pub(crate) fn keep_manner(&mut self, address: &str, path: &[u8], how: Manner) {
        let number = number(address, path);
        self.manners.retain(|(of, _)| *of != number);
        self.manners.push((number, how));
        let over = self.manners.len().saturating_sub(MOST);
        self.manners.drain(..over);
        self.changed = true;
    }

    pub(crate) fn manner_of(&self, address: &str, path: &[u8]) -> Option<Manner> {
        let number = number(address, path);
        let of = self.manners.iter().find(|(of, _)| *of == number);
        of.map(|(_, how)| *how)
    }

    pub(crate) fn words(&self) -> String {
        let [_, time, size, kind] = self.widths;
        let bits = [
            self.off[1],
            self.off[2],
            self.off[3],
            self.side_hidden,
            self.plain_dates,
            self.way_hidden,
        ];
        let bits: String = bits.map(|b| if b { '1' } else { '0' }).iter().collect();
        let mut out = format!(
            "{} ~look:{time:.0}:{size:.0}:{kind:.0}:{:.0}:{:.0}:{bits}",
            place_words(&self.favourites),
            self.column,
            self.side
        );
        // What came later has a word of its own, and only where somebody chose it: older settings stay as they are.
        let more = [
            self.info,
            self.icon_facts,
            self.no_column_facts,
            self.bare_strip,
            self.more[0],
            self.more[1],
        ];
        if more.contains(&true) {
            let bits: String = more.map(|b| if b { '1' } else { '0' }).iter().collect();
            out += &format!(" ~more:{bits}");
        }
        // A search was kept by hand, as a favourite is, so it goes before the folders that only have a look.
        for search in self.searches.iter().take(SEARCHES) {
            let word = format!(
                " ~seek:{}:{}:{}",
                hex(search.address.as_bytes()),
                hex(&search.path),
                hex(search.words.as_bytes())
            );
            if out.len() + word.len() <= LONGEST {
                out += &word;
            }
        }
        let each = " ~view::".len() + 16 + 6;
        let room = LONGEST.saturating_sub(out.len()) / each;
        let over = self.manners.len().saturating_sub(room);
        for (number, how) in &self.manners[over..] {
            out += &format!(" ~view:{number:016x}:{}", code(*how));
        }
        out
    }

    /// From what was kept. What cannot be read is as it is at first.
    pub(crate) fn from_words(words: &str) -> Self {
        let own = |word: &&str| word.starts_with('~');
        let (own, others): (Vec<_>, Vec<_>) = words.split(' ').partition(own);
        let mut new = Self::new(places(&others.join(" ")));
        for word in own {
            if let Some((number, code)) = word
                .strip_prefix("~view:")
                .and_then(|rest| rest.split_once(':'))
                && let (Ok(number), Some(how)) = (u64::from_str_radix(number, 16), manner(code))
                && new.manners.len() < MOST
            {
                new.manners.push((number, how));
            } else if let Some(rest) = word.strip_prefix("~look:") {
                new.take_look(rest);
            } else if let Some(rest) = word.strip_prefix("~more:") {
                let bits: Vec<bool> = rest.chars().map(|c| c == '1').collect();
                if let [
                    info,
                    icon_facts,
                    no_column_facts,
                    bare_strip,
                    rights,
                    ending,
                ] = bits[..]
                {
                    (new.info, new.icon_facts) = (info, icon_facts);
                    (new.no_column_facts, new.bare_strip) = (no_column_facts, bare_strip);
                    new.more = [rights, ending];
                }
            } else if let Some(kept) = word.strip_prefix("~seek:").and_then(search)
                && new.searches.len() < SEARCHES
                && !new.searches.contains(&kept)
            {
                new.searches.push(kept);
            }
        }
        new
    }

    fn take_look(&mut self, words: &str) -> Option<()> {
        let mut parts = words.split(':');
        let mut number = |from: f32, to: f32| {
            let number: f32 = parts.next()?.parse().ok()?;
            (from..=to).contains(&number).then_some(number)
        };
        let widths = [number(50., 400.)?, number(50., 400.)?, number(50., 400.)?];
        let (column, side) = (number(120., 600.)?, number(120., 500.)?);
        let mut bits: Vec<bool> = parts.next()?.chars().map(|c| c == '1').collect();
        // Older settings have five flags. Their path bar starts visible too.
        if bits.len() == 5 {
            bits.push(false);
        }
        let [time, size, kind, side_hidden, plain_dates, way_hidden] = bits[..] else {
            return None;
        };
        self.widths = [0., widths[0], widths[1], widths[2]];
        self.off = [false, time, size, kind];
        (self.column, self.side) = (column, side);
        (self.side_hidden, self.plain_dates) = (side_hidden, plain_dates);
        self.way_hidden = way_hidden;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::files::places::Place;

    #[test]
    fn the_look_of_folders_comes_back_and_their_names_are_not_kept() {
        let mut all = Common::new(vec![Place::folder("", b"/kept".to_vec())]);
        let how = Manner {
            look: Look::Icons,
            by: By::Size,
            down: true,
            folders_first: false,
            big: 2,
            group: Group::Time,
        };
        all.keep_manner("sftp://ada@box.test", b"/secret", how);
        (all.widths, all.column, all.side) = ([0., 160., 90., 70.], 300., 250.);
        all.off = [false, false, true, false];
        (all.side_hidden, all.plain_dates) = (true, true);
        let words = all.words();
        assert!(!words.contains("secret") && !words.contains("box.test"));
        assert!(xiu_core::recent::is_kept(&words), "{words}");
        let back = Common::from_words(&words);
        assert_eq!(back.words(), words);
        assert_eq!(back.favourites, all.favourites);
        assert_eq!(back.manner_of("sftp://ada@box.test", b"/secret"), Some(how));
        assert_eq!(back.manner_of("", b"/secret"), None);
        assert!(
            words.ends_with(":021022"),
            "the group is the sixth number: {words}"
        );
        // What came later is kept only where it was chosen: what older versions kept reads the same, and is
        // written the same.
        assert!(!words.contains("~more") && !words.contains("~seek"));
        let old = "none ~look:150:84:130:236:190:000000 ~view:00000000000000aa:01011";
        assert_eq!(Common::from_words(old).words(), old);
        let plain = Common::from_words(old).manners[0].1;
        assert_eq!((plain.group, plain.look), (Group::None, Look::Icons));
        (all.info, all.bare_strip, all.more) = (true, true, [false, true]);
        let search = |words: &str| KeptSearch {
            address: "sftp://ada@box.test".into(),
            path: b"/a b\xff".to_vec(),
            words: words.into(),
        };
        all.searches = vec![search("kind:picture größe"), search("x")];
        let words = all.words();
        assert!(xiu_core::recent::is_kept(&words), "{words}");
        assert!(words.contains(" ~more:100101 ") && !words.contains("picture"));
        let back = Common::from_words(&words);
        assert_eq!(back.words(), words);
        assert_eq!(back.searches, all.searches);
        assert_eq!(
            (
                back.info,
                back.icon_facts,
                back.no_column_facts,
                back.bare_strip
            ),
            (true, false, false, true)
        );
        assert_eq!(back.more, [false, true]);
        (all.info, all.bare_strip, all.more) = (false, false, [false; 2]);
        all.searches.clear();
        // What is broken changes nothing.
        let first = Common::new(Vec::new()).words();
        for odd in [
            "~more:1",
            "~more:1111111",
            "~seek:zz:2f:78",
            "~seek:2f:78",
            "~seek::2f::",
            "~seek::2f:78:78",
            "~seek::2f:ff",
            "~view:01:010114",
            "~view:01:0101",
            "~look:9:9:9:9:9:00000",
            "~look:100",
            "~view:zz:01011",
            "~view:01:91011",
            "~look:NaN:90:90:300:200:00000",
        ] {
            assert_eq!(Common::from_words(&format!("none {odd}")).words(), first);
        }
        // However many there are, what is kept has an end.
        for n in 0..1000u32 {
            all.keep_manner("", &n.to_be_bytes(), how);
        }
        assert!(xiu_core::recent::is_kept(&all.words()));
        assert!(all.manner_of("", &0u32.to_be_bytes()).is_none());
        assert!(all.manner_of("", &999u32.to_be_bytes()).is_some());
        let far = |n: u8| Place::folder("", [b"/".to_vec(), vec![b'a' + n; 170]].concat());
        all.favourites = (0..60).map(|n| far(n % 26)).collect();
        assert!(xiu_core::recent::is_kept(&all.words()));
    }
}
