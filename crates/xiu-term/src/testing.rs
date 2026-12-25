//! Generated streams for the tests and the bench: a fixed-seed generator.

/// xorshift64*: small, fixed-seed, the same on every system.
#[derive(Clone, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0.max(1);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number in `0..n` (`n` > 0).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n.max(1)
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

/// Bytes of any value.
pub fn random_bytes(rng: &mut Rng, n: usize) -> Vec<u8> {
    (0..n).map(|_| rng.next_u64() as u8).collect()
}

const TEXT: &[&str] = &[
    "hello",
    " ",
    "world",
    "修",
    "日本語",
    "👩\u{200D}💻",
    "e\u{0301}",
    "⚠\u{FE0F}",
    "\u{200B}",
    "│",
    "Ω",
    "🇺🇸",
    "\u{10B000}",
    "a\u{0301}\u{0302}\u{0303}",
    "ｱ",
    "한글",
    "\t",
    "\r\n",
    "\n",
    "\x08",
    "\x07",
    "\x0e",
    "\x0f",
];

const FINALS: &[u8] = b"@ABCDEFGHIJKLMPSTXZ`abcdefghlmnqrstuW";

fn number(rng: &mut Rng) -> String {
    match rng.below(6) {
        0 => String::new(),
        1 => "0".into(),
        2 => "65535".into(),
        3 => "99999".into(),
        _ => rng.below(300).to_string(),
    }
}

/// A structured stream: valid CSI, OSC, DCS and ESC sequences with edge parameters, text of every width, controls,
/// APC/PM/SOS strings and a few stray bytes. OSC strings stay under 4 KiB and 16 parameters.
pub fn structured(rng: &mut Rng, n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(n + 64);
    while out.len() < n {
        match rng.below(16) {
            0..=5 => out.extend_from_slice(rng.pick(TEXT).as_bytes()),
            6..=8 => {
                out.extend_from_slice(b"\x1b[");
                out.extend_from_slice(rng.pick(&["", "?", ">", "=", "<", "!"]).as_bytes());
                let k = rng.below(5);
                for i in 0..k {
                    if i > 0 {
                        out.push(if rng.below(5) == 0 { b':' } else { b';' });
                    }
                    out.extend_from_slice(number(rng).as_bytes());
                }
                if rng.below(8) == 0 {
                    out.extend_from_slice(rng.pick(&[" ", "$", "\"", "'"]).as_bytes());
                }
                out.push(*rng.pick(FINALS));
            }
            9 => {
                let sgr = [
                    "38;2;1;2;3",
                    "48:2::4:5:6",
                    "38;5;200",
                    "4:3",
                    "1;3;7;9;53",
                    "0",
                    "58;2;9;9;9",
                    "21",
                ];
                out.extend_from_slice(format!("\x1b[{}m", rng.pick(&sgr)).as_bytes());
            }
            10 => {
                let body = rng.pick(&[
                    "0;title",
                    "2;a;b;c",
                    "4;1;?",
                    "4;1;rgb:ff/00/00",
                    "10;?",
                    "11;#102030",
                    "8;id=x;https://example.com/a;b",
                    "8;;",
                    "52;c;aGVsbG8=",
                    "52;c;?",
                    "7;file://h/tmp",
                    "133;A",
                    "20462;q",
                    "104",
                    "1337;x",
                ]);
                out.extend_from_slice(b"\x1b]");
                out.extend_from_slice(body.as_bytes());
                out.extend_from_slice(rng.pick(&["\x07", "\x1b\\", "\x18", "\x1b[m"]).as_bytes());
            }
            11 => {
                let dcs = [
                    "$qm",
                    "$qr",
                    "$q q",
                    "+q544e;436f",
                    "+q4d41524b4552",
                    "qsixel#0~~",
                    "1$tx",
                ];
                out.extend_from_slice(format!("\x1bP{}\x1b\\", rng.pick(&dcs)).as_bytes());
            }
            12 => {
                let esc = [
                    "7", "8", "D", "E", "H", "M", "c", "=", ">", "(0", "(B", ")0", "%G", "#8", "Z",
                    "\\",
                ];
                out.extend_from_slice(format!("\x1b{}", rng.pick(&esc)).as_bytes());
            }
            13 => {
                let s = [
                    "\x1b_Gi=1,a=q;AAAA\x1b\\",
                    "\x1b^pm\x1b\\",
                    "\x1bXsos\x1b\\",
                    "\x1b\x1b]0;x\x07",
                ];
                out.extend_from_slice(rng.pick(&s).as_bytes());
            }
            14 => {
                let modes = [
                    "?1049", "?47", "?1047", "?1048", "?6", "?7", "?25", "?2004", "?1000", "?1006",
                    "4", "20",
                ];
                let hl = if rng.below(2) == 0 { "h" } else { "l" };
                out.extend_from_slice(format!("\x1b[{}{hl}", rng.pick(&modes)).as_bytes());
            }
            _ => out.push(rng.next_u64() as u8),
        }
    }
    out
}
