//! A Start menu shortcut, written by hand after Microsoft's [MS-SHLLINK]: the header, the link information with the
//! target's path, the texts and the path again as environment variable data. It has no list of shell items: their
//! layout is not published, and the shell makes them from that last path (a test asks it).

const HEADER: usize = 0x4c;
/// 00021401-0000-0000-C000-000000000046
const CLASS: [u8; 16] = [1, 0x14, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const HAS_ID_LIST: u32 = 1;
const HAS_LINK_INFO: u32 = 2;
/// Link information, a description, a working folder, an icon, texts in UTF-16.
const FLAGS: u32 = HAS_LINK_INFO | 1 << 2 | 1 << 4 | 1 << 6 | 1 << 7 | 1 << 9;
/// The link information's header with the places of the UTF-16 texts.
const INFO_HEADER: u32 = 0x24;

pub struct Shortcut<'a> {
    pub target: &'a str,
    pub about: &'a str,
    /// Where the program starts; may name environment variables.
    pub folder: &'a str,
    pub icon: &'a str,
}

fn wide(text: &str) -> impl Iterator<Item = u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes)
}

/// For programs without Unicode; where both forms are, the other one is used.
fn ansi(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
        .chain([0])
        .collect()
}

impl Shortcut<'_> {
    /// The file. It has no times, so the same shortcut has the same bytes.
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut number = |n: u32| out.extend(n.to_le_bytes());
        number(HEADER as u32);
        for part in CLASS.chunks(4) {
            number(u32::from_le_bytes(part.try_into().expect("four bytes")));
        }
        number(FLAGS);
        // the target is a plain file; no times (3 × 8 bytes), no size, the first icon, a normal window, no key
        number(0x20);
        for value in [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0] {
            number(value);
        }

        // a fixed drive without serial number and label
        let volume: Vec<u8> = [0x11u32, 3, 0, 0x10]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .chain([0])
            .collect();
        let old = ansi(self.target);
        let path = INFO_HEADER + volume.len() as u32;
        let suffix = path + old.len() as u32;
        let path_wide = suffix + 1;
        let suffix_wide = path_wide + wide(self.target).count() as u32;
        for value in [
            suffix_wide + 2,
            INFO_HEADER,
            1,
            INFO_HEADER,
            path,
            0,
            suffix,
            path_wide,
            suffix_wide,
        ] {
            number(value);
        }
        out.extend(volume);
        out.extend(old);
        out.push(0);
        out.extend(wide(self.target));
        out.extend([0, 0]);

        for text in [self.about, self.folder, self.icon] {
            let units: Vec<u16> = text.encode_utf16().collect();
            out.extend((units.len() as u16).to_le_bytes());
            out.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        }
        // the path once more as Windows' own "environment variable" data: the shell takes the target from here when
        // there is no list of shell items
        out.extend(0x314u32.to_le_bytes());
        out.extend(0xa000_0001u32.to_le_bytes());
        let mut fixed = |text: Vec<u8>, size: usize| {
            let end = out.len() + size;
            out.extend(text);
            out.resize(end, 0);
        };
        fixed(ansi(self.target), 260);
        fixed(wide(self.target).collect(), 520);
        // no more data
        out.extend([0; 4]);
        out
    }
}

/// The path a shortcut's link information names, also after Windows has written the file anew; `None` for a
/// shortcut without one and for anything else.
pub fn target(bytes: &[u8]) -> Option<String> {
    let number = |at: usize| {
        Some(u32::from_le_bytes(
            bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
        ))
    };
    if number(0)? as usize != HEADER || bytes.get(4..20)? != CLASS {
        return None;
    }
    let flags = number(20)?;
    let mut info = HEADER;
    if flags & HAS_ID_LIST != 0 {
        info += 2 + usize::from(u16::from_le_bytes(
            bytes.get(info..info + 2)?.try_into().ok()?,
        ));
    }
    if flags & HAS_LINK_INFO == 0 || number(info + 8)? & 1 == 0 {
        return None;
    }
    let rest = bytes.get(info..info.checked_add(number(info)? as usize)?)?;
    if number(info + 4)? >= INFO_HEADER {
        let start = number(info + 28)? as usize;
        let units = rest
            .get(start..)?
            .as_chunks()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b));
        return String::from_utf16(&units.take_while(|u| *u != 0).collect::<Vec<_>>()).ok();
    }
    let start = number(info + 16)? as usize;
    let text: Vec<u8> = rest
        .get(start..)?
        .iter()
        .copied()
        .take_while(|b| *b != 0)
        .collect();
    // in the code page of that computer: only the common part of all of them is safe to read
    text.is_ascii().then(|| String::from_utf8(text).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: Shortcut = Shortcut {
        target: "C:\\é b\\x.exe",
        about: "Xiu",
        folder: "%USERPROFILE%",
        icon: "C:\\é b\\x.ico",
    };

    #[test]
    fn the_file_has_the_documented_layout() {
        let bytes = SAMPLE.bytes();
        let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        // ShellLinkHeader
        assert_eq!(number(0), 0x4c);
        assert_eq!(
            bytes[4..20],
            [1, 20, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]
        );
        assert_eq!(number(20), 0b10_1101_0110);
        assert_eq!(number(24), 0x20);
        assert!(bytes[28..60].iter().all(|b| *b == 0));
        assert_eq!(number(60), 1);
        assert!(bytes[64..76].iter().all(|b| *b == 0));
        // LinkInfo
        let info = &bytes[76..76 + number(76) as usize];
        let field = |i: usize| number(76 + i * 4) as usize;
        assert_eq!((field(1), field(2), field(5)), (0x24, 1, 0));
        let volume = &info[field(3)..field(4)];
        assert_eq!(
            volume,
            [17, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 0]
        );
        assert_eq!(&info[field(4)..field(6)], b"C:\\? b\\x.exe\0");
        assert_eq!(info[field(6)], 0);
        let path: Vec<u8> = SAMPLE
            .target
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .chain([0, 0])
            .collect();
        assert_eq!(info[field(7)..field(8)], path);
        assert_eq!(info[field(8)..], [0, 0]);
        // StringData, then the end of ExtraData
        let mut rest = &bytes[76 + info.len()..];
        for text in [SAMPLE.about, SAMPLE.folder, SAMPLE.icon] {
            let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert_eq!(rest[..2], ((units.len() / 2) as u16).to_le_bytes());
            assert_eq!(rest[2..2 + units.len()], units);
            rest = &rest[2 + units.len()..];
        }
        // EnvironmentVariableDataBlock: its size, its signature, the path twice in fields of 260 characters
        assert_eq!(rest.len(), 0x314 + 4);
        assert_eq!(rest[..8], [0x14, 3, 0, 0, 1, 0, 0, 0xa0]);
        assert_eq!(&rest[8..21], b"C:\\? b\\x.exe\0");
        assert_eq!(rest[268..268 + path.len()], path);
        assert!(
            rest[21..268]
                .iter()
                .chain(&rest[268 + path.len()..])
                .all(|b| *b == 0)
        );
    }

    #[test]
    fn the_target_is_read_back_also_from_other_writers() {
        let bytes = SAMPLE.bytes();
        assert_eq!(target(&bytes).as_deref(), Some(SAMPLE.target));
        // Windows adds a list of shell items before the link information
        let mut more = bytes.clone();
        more[20] |= 1;
        more.splice(76..76, [4, 0, 9, 9, 0, 0]);
        assert_eq!(target(&more).as_deref(), Some(SAMPLE.target));
        // link information without the UTF-16 paths
        let mut old = Shortcut {
            target: "C:\\x.exe",
            ..SAMPLE
        }
        .bytes();
        old[80] = 0x1c;
        assert_eq!(target(&old).as_deref(), Some("C:\\x.exe"));
        let mut old = bytes.clone();
        old[80] = 0x1c;
        assert_eq!(target(&old).as_deref(), Some("C:\\? b\\x.exe"));
        let mut none = bytes.clone();
        none[20] &= !2;
        assert_eq!(target(&none), None);
        assert_eq!(target(b"[InternetShortcut]"), None);
        for end in 0..76 + 0x24 {
            assert_eq!(target(&bytes[..end]), None);
        }
    }
}
