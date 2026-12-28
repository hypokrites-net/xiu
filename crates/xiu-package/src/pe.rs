//! The libraries a 64-bit Windows program asks for when it starts, from its import tables (PE format: the import
//! and the delay-load import directory).

/// Whether a library comes with the Visual C++ redistributable, not with Windows.
pub fn redistributable(library: &str) -> bool {
    let name = library.to_ascii_lowercase();
    ["vcruntime", "msvcp", "concrt", "vccorlib"]
        .iter()
        .any(|w| name.starts_with(w))
}

struct Image<'a> {
    bytes: &'a [u8],
    /// Address, size in the file and place in the file of each section.
    sections: Vec<[u32; 3]>,
}

impl Image<'_> {
    fn number(&self, at: usize) -> Option<u32> {
        let bytes = self.bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }

    /// Where the byte at an address of the loaded image is in the file.
    fn place(&self, address: u32) -> Option<usize> {
        self.sections.iter().find_map(|[start, size, file]| {
            let inside = address.checked_sub(*start).filter(|i| i < size)?;
            Some(*file as usize + inside as usize)
        })
    }

    fn name(&self, address: u32) -> Option<String> {
        let rest = self.bytes.get(self.place(address)?..)?;
        let end = rest.iter().take(260).position(|b| *b == 0)?;
        let name = std::str::from_utf8(&rest[..end]).ok()?;
        (!name.is_empty()).then(|| name.to_owned())
    }

    /// One directory: entries of `size` bytes with the name's address at `name`, ended by one without a name.
    fn names(&self, address: u32, size: usize, name: usize, found: &mut Vec<String>) -> Option<()> {
        if address == 0 {
            return Some(());
        }
        let start = self.place(address)?;
        for i in 0..4096 {
            match self.number(start + i * size + name)? {
                0 => return Some(()),
                address => found.push(self.name(address)?),
            }
        }
        None
    }
}

/// Where the linker's part of the program ends: what lies behind it is not loaded, and a signature goes there too.
/// `None` when the sections cannot be read or are cut.
pub fn end(bytes: &[u8]) -> Option<usize> {
    let image = image(bytes)?.0;
    let ends = image.sections.iter().map(|[_, size, file]| {
        // a section without bytes in the file says nothing about it
        if *size == 0 {
            0
        } else {
            *file as usize + *size as usize
        }
    });
    ends.max().filter(|end| (1..=bytes.len()).contains(end))
}

/// Whether Windows starts it without a console.
pub fn is_windowed(bytes: &[u8]) -> bool {
    let subsystem = image(bytes).and_then(|(image, optional)| image.number(optional + 68));
    subsystem.is_some_and(|s| s & 0xffff == 2)
}

/// `None` when the tables cannot be read whole.
pub fn imports(bytes: &[u8]) -> Option<Vec<String>> {
    let (image, optional) = image(bytes)?;
    let mut found = Vec::new();
    image.names(image.number(optional + 112 + 8)?, 20, 12, &mut found)?;
    image.names(image.number(optional + 112 + 13 * 8)?, 32, 4, &mut found)?;
    Some(found)
}

/// The sections, and where the optional header is.
fn image(bytes: &[u8]) -> Option<(Image<'_>, usize)> {
    let mut image = Image {
        bytes,
        sections: Vec::new(),
    };
    let header = image.number(0x3c)? as usize;
    let count = image.number(header + 4)? >> 16;
    let optional = header + 24;
    let size = (image.number(header + 20)? & 0xffff) as usize;
    // PE32+, with as many directories as are used here
    if image.number(optional)? & 0xffff != 0x20b
        || image.number(optional + 108)? < 14
        || size < 112 + 14 * 8
    {
        return None;
    }
    for i in 0..count as usize {
        let at = optional + size + i * 40;
        image.sections.push([
            image.number(at + 12)?,
            image.number(at + 16)?,
            image.number(at + 20)?,
        ]);
    }
    Some((image, optional))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A program of one section with these imports.
    pub fn program(now: &[&str], later: &[&str]) -> Vec<u8> {
        const SECTION: u32 = 0x1000;
        const FILE: u32 = 0x200;
        let mut data = vec![0u8; 20 * (now.len() + 1) + 32 * (later.len() + 1)];
        let delay = 20 * (now.len() + 1);
        for (i, name) in now.iter().chain(later).enumerate() {
            let at = if i < now.len() {
                i * 20 + 12
            } else {
                delay + (i - now.len()) * 32 + 4
            };
            let address = SECTION + data.len() as u32;
            data[at..at + 4].copy_from_slice(&address.to_le_bytes());
            data.extend(name.as_bytes());
            data.push(0);
        }
        let mut out = vec![0u8; FILE as usize];
        let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, b"MZ");
        put(0x3c, &0x40u32.to_le_bytes());
        put(0x40, b"PE\0\0\x64\x86\x01\0");
        put(0x40 + 20, &240u16.to_le_bytes());
        put(0x58, &0x20bu16.to_le_bytes());
        put(0x58 + 68, &2u16.to_le_bytes());
        put(0x58 + 108, &16u32.to_le_bytes());
        put(0x58 + 120, &SECTION.to_le_bytes());
        put(0x58 + 112 + 13 * 8, &(SECTION + delay as u32).to_le_bytes());
        for (i, value) in [data.len() as u32, SECTION, data.len() as u32, FILE]
            .iter()
            .enumerate()
        {
            put(0x58 + 240 + 8 + i * 4, &value.to_le_bytes());
        }
        out.extend(data);
        out
    }

    #[test]
    fn both_import_tables_are_read() {
        let bytes = program(&["KERNEL32.dll", "VCRUNTIME140.dll"], &["shell32.dll"]);
        assert_eq!(
            imports(&bytes).unwrap(),
            ["KERNEL32.dll", "VCRUNTIME140.dll", "shell32.dll"]
        );
        assert_eq!(imports(&program(&[], &[])).unwrap(), Vec::<String>::new());
        for name in ["VCRUNTIME140.dll", "vcruntime140_1.dll", "MSVCP140.dll"] {
            assert!(redistributable(name));
        }
        assert!(!redistributable("kernel32.dll") && !redistributable("ucrtbase.dll"));
        // a 32-bit program has its tables elsewhere
        let mut old = bytes.clone();
        old[0x59] = 1;
        assert_eq!(imports(&old), None);
        // cut anywhere it is refused, never read past its end
        for end in 0..bytes.len() {
            assert_eq!(imports(&bytes[..end]), None, "{end}");
        }
    }

    #[test]
    fn the_end_is_that_of_the_last_section() {
        let bytes = program(&["KERNEL32.dll"], &[]);
        assert_eq!(end(&bytes), Some(bytes.len()));
        assert_eq!(end(&[&bytes[..], b"behind it"].concat()), Some(bytes.len()));
        for cut in 0..bytes.len() {
            assert_eq!(end(&bytes[..cut]), None, "{cut}");
        }
        assert!(is_windowed(&bytes));
        let mut console = bytes;
        console[0x58 + 68] = 3;
        assert!(!is_windowed(&console) && !is_windowed(b"MZ"));
    }

    /// The program that runs this test, as the linker made it.
    #[cfg(windows)]
    #[test]
    fn a_real_program_is_read() {
        let own = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(end(&own), Some(own.len()));
        assert!(!is_windowed(&own));
        let found = imports(&own).unwrap();
        assert!(
            found.iter().any(|n| n.eq_ignore_ascii_case("kernel32.dll")),
            "{found:?}"
        );
    }
}
