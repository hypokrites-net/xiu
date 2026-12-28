//! The telnet protocol without any I/O: RFC 854 with the options binary (856), echo (857), suppress go ahead (858),
//! terminal type (1091) and window size (1073). Xiu asks for nothing by itself and only answers, as RFC 1143 wants it:
//! what changes nothing gets no answer, so two sides cannot go on talking for ever. Everything that is kept of what a
//! server sends has a limit here.

use xiu_core::telnet::Enter;

pub(super) const SE: u8 = 240;
pub(super) const BREAK: u8 = 243;
pub(super) const ARE_YOU_THERE: u8 = 246;
pub(super) const SB: u8 = 250;
pub(super) const WILL: u8 = 251;
pub(super) const WONT: u8 = 252;
pub(super) const DO: u8 = 253;
pub(super) const DONT: u8 = 254;
pub(super) const IAC: u8 = 255;

pub(super) const BINARY: u8 = 0;
pub(super) const ECHO: u8 = 1;
pub(super) const GO_AHEAD: u8 = 3;
/// Never agreed to, and its refusal is the answer that it wants (RFC 860). Some servers ask with it whether somebody
/// is still there.
pub(super) const TIMING_MARK: u8 = 6;
pub(super) const TERMINAL_TYPE: u8 = 24;
pub(super) const WINDOW_SIZE: u8 = 31;

/// The name of `xterm-256color` as RFC 1091 writes it.
const TERMINAL: &[u8] = b"XTERM-256COLOR";
/// In a talk about the terminal type.
const IS: u8 = 0;
const SEND: u8 = 1;

/// So often one option is refused on one side. Who asks on does not want an answer.
const REFUSALS: u8 = 16;
/// So often the terminal type is told.
const TYPES: u8 = 64;
/// What is kept of a talk about an option. Those that Xiu knows have one byte.
const SUB_KEPT: usize = 64;
/// A talk that has not ended after so many bytes is none.
const SUB_LONGEST: usize = 4096;

/// What the next byte of the server is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    Text,
    Command,
    /// The option of a WILL, WONT, DO or DONT.
    Option(u8),
    Sub,
    /// Behind an IAC in a talk about an option.
    SubCommand,
}

/// One side of the connection: what it does, and how often Xiu refused it something.
struct Side {
    does: [bool; 256],
    refused: [u8; 256],
}

impl Side {
    fn new() -> Self {
        Self {
            does: [false; 256],
            refused: [0; 256],
        }
    }

    /// Whether one more refusal is said.
    fn refuse(&mut self, option: u8) -> bool {
        if option == TIMING_MARK {
            return true;
        }
        let count = &mut self.refused[usize::from(option)];
        *count = count.saturating_add(1);
        *count <= REFUSALS
    }
}

pub(super) struct Protocol {
    at: At,
    xiu: Side,
    server: Side,
    types: u8,
    sub: Vec<u8>,
    /// All bytes of the talk, those that were not kept too.
    sub_len: usize,
    size: (u16, u16),
    /// The last byte of the text was CR.
    after_cr: bool,
    /// Neither a command nor an escape sequence came yet: what is there may not know what a terminal is.
    plain: bool,
}

impl Protocol {
    pub(super) fn new(size: (u16, u16)) -> Self {
        Self {
            at: At::Text,
            xiu: Side::new(),
            server: Side::new(),
            types: 0,
            sub: Vec::new(),
            sub_len: 0,
            size,
            after_cr: false,
            plain: true,
        }
    }

    /// Whether the server said that it shows what is typed.
    pub(super) fn server_echoes(&self) -> bool {
        self.server.does[usize::from(ECHO)]
    }

    fn sends_binary(&self) -> bool {
        self.xiu.does[usize::from(BINARY)]
    }

    /// What came from the server: its text goes to `text`, and each whole answer to `answer`.
    pub(super) fn receive(
        &mut self,
        bytes: &[u8],
        text: &mut Vec<u8>,
        answer: &mut dyn FnMut(&[u8]),
    ) {
        for &b in bytes {
            match self.at {
                At::Text if b == IAC => self.at = At::Command,
                At::Text => self.text(b, text),
                At::Command => {
                    self.at = At::Text;
                    match b {
                        // Doubled, it is a byte of the text.
                        IAC => self.text(b, text),
                        WILL | WONT | DO | DONT => self.at = At::Option(b),
                        SB => {
                            self.sub.clear();
                            self.sub_len = 0;
                            self.at = At::Sub;
                        }
                        // The others ask nothing of a terminal.
                        _ => {}
                    }
                    if b != IAC {
                        self.plain = false;
                    }
                }
                At::Option(verb) => {
                    self.at = At::Text;
                    self.option(verb, b, answer);
                }
                At::Sub if b == IAC => self.at = At::SubCommand,
                At::Sub => self.sub(b),
                At::SubCommand if b == IAC => {
                    self.at = At::Sub;
                    self.sub(b);
                }
                At::SubCommand => {
                    // SE ends it. Any other command there is a mistake, and ends it too.
                    self.at = At::Text;
                    if b == SE {
                        self.talk(answer);
                    }
                }
            }
        }
    }

    fn text(&mut self, b: u8, text: &mut Vec<u8>) {
        let after_cr = std::mem::replace(&mut self.after_cr, b == b'\r');
        match b {
            0 if after_cr && !self.server.does[usize::from(BINARY)] => return,
            0x1b => self.plain = false,
            // A server that only sends text can end its lines with LF alone.
            b'\n' if self.plain && !after_cr => text.push(b'\r'),
            _ => {}
        }
        text.push(b);
    }

    fn sub(&mut self, b: u8) {
        self.sub_len += 1;
        if self.sub.len() < SUB_KEPT {
            self.sub.push(b);
        }
        if self.sub_len > SUB_LONGEST {
            self.at = At::Text;
        }
    }

    fn option(&mut self, verb: u8, option: u8, answer: &mut dyn FnMut(&[u8])) {
        let at = usize::from(option);
        let (side, known, yes, no) = match verb {
            WILL | WONT => {
                let known = matches!(option, BINARY | ECHO | GO_AHEAD);
                (&mut self.server, known, DO, DONT)
            }
            _ => {
                let known = matches!(option, BINARY | GO_AHEAD | TERMINAL_TYPE | WINDOW_SIZE);
                (&mut self.xiu, known, WILL, WONT)
            }
        };
        let wanted = matches!(verb, WILL | DO);
        if wanted == side.does[at] {
            return;
        }
        if wanted && !known {
            if side.refuse(option) {
                answer(&[IAC, no, option]);
            }
            return;
        }
        side.does[at] = wanted;
        answer(&[IAC, if wanted { yes } else { no }, option]);
        if verb == DO && option == WINDOW_SIZE {
            answer(&self.window_size());
        }
    }

    /// A whole talk about an option.
    fn talk(&mut self, answer: &mut dyn FnMut(&[u8])) {
        let known = self.xiu.does[usize::from(TERMINAL_TYPE)];
        if known && self.sub == [TERMINAL_TYPE, SEND] && self.types < TYPES {
            self.types += 1;
            let mut told = vec![IAC, SB, TERMINAL_TYPE, IS];
            told.extend_from_slice(TERMINAL);
            told.extend_from_slice(&[IAC, SE]);
            answer(&told);
        }
    }

    fn window_size(&self) -> Vec<u8> {
        let mut told = vec![IAC, SB, WINDOW_SIZE];
        let (cols, rows) = self.size;
        for b in cols.to_be_bytes().into_iter().chain(rows.to_be_bytes()) {
            told.push(b);
            if b == IAC {
                told.push(b);
            }
        }
        told.extend_from_slice(&[IAC, SE]);
        told
    }

    /// The window has another size. What the server is told of it, if it wants to know.
    pub(super) fn resize(&mut self, size: (u16, u16)) -> Option<Vec<u8>> {
        let changed = self.size != size;
        self.size = size;
        (changed && self.xiu.does[usize::from(WINDOW_SIZE)]).then(|| self.window_size())
    }

    /// What is typed or pasted, as it goes to the server: at most two bytes for each.
    pub(super) fn send(&self, bytes: &[u8], enter: Enter, out: &mut Vec<u8>) {
        for &b in bytes {
            match b {
                b'\r' => out.extend_from_slice(match enter {
                    Enter::Standard if !self.sends_binary() => b"\r\n",
                    Enter::CrLf => b"\r\n",
                    Enter::Lf => b"\n",
                    Enter::Cr if !self.sends_binary() => b"\r\0",
                    Enter::Standard | Enter::Cr => b"\r",
                }),
                IAC => out.extend_from_slice(&[IAC, IAC]),
                b => out.push(b),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(p: &mut Protocol, bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut text, mut answers) = (Vec::new(), Vec::new());
        p.receive(bytes, &mut text, &mut |a| answers.extend_from_slice(a));
        (text, answers)
    }

    fn sent(p: &Protocol, bytes: &[u8], enter: Enter) -> Vec<u8> {
        let mut out = Vec::new();
        p.send(bytes, enter, &mut out);
        out
    }

    /// The first words of a telnetd on Linux, and what it answers with.
    const LINUX: &[u8] = &[
        IAC, DO, 24, IAC, DO, 32, IAC, DO, 35, IAC, DO,
        39, // terminal type, speed, X display, environment
        IAC, WILL, 3, IAC, DO, 1, IAC, DO, 31, IAC, WILL, 5, IAC, DO, 33,
    ];

    #[test]
    fn a_recorded_login_is_answered_and_only_its_text_is_shown() {
        for cut in [1, 2, 3, 7, LINUX.len()] {
            let mut p = Protocol::new((80, 24));
            let mut all = (Vec::new(), Vec::new());
            for part in LINUX.chunks(cut) {
                let (text, answers) = talk(&mut p, part);
                all.0.extend(text);
                all.1.extend(answers);
            }
            assert!(all.0.is_empty());
            let expected = [
                &[IAC, WILL, 24, IAC, WONT, 32, IAC, WONT, 35, IAC, WONT, 39][..],
                &[IAC, DO, 3, IAC, WONT, 1, IAC, WILL, 31],
                &[IAC, SB, 31, 0, 80, 0, 24, IAC, SE],
                &[IAC, DONT, 5, IAC, WONT, 33],
            ]
            .concat();
            assert_eq!(all.1, expected, "in parts of {cut}");
            let ask = [IAC, SB, 24, 1, IAC, SE];
            let name = [&[IAC, SB, 24, 0][..], b"XTERM-256COLOR", &[IAC, SE]].concat();
            assert_eq!(talk(&mut p, &ask), (Vec::new(), name));
            assert!(!p.server_echoes());
            let last = [&[IAC, WILL, 1][..], b"box login: "].concat();
            let expected = (b"box login: ".to_vec(), vec![IAC, DO, 1]);
            assert_eq!(talk(&mut p, &last), expected);
            assert!(p.server_echoes());
        }
    }

    #[test]
    fn what_changes_nothing_gets_no_answer_and_what_is_taken_back_gets_one() {
        let mut p = Protocol::new((80, 24));
        for option in [BINARY, GO_AHEAD, WINDOW_SIZE, TERMINAL_TYPE] {
            assert!(!talk(&mut p, &[IAC, DO, option]).1.is_empty());
            assert!(talk(&mut p, &[IAC, DO, option]).1.is_empty());
            assert_eq!(talk(&mut p, &[IAC, DONT, option]).1, [IAC, WONT, option]);
            assert!(talk(&mut p, &[IAC, DONT, option]).1.is_empty());
        }
        for option in [BINARY, ECHO, GO_AHEAD] {
            assert_eq!(talk(&mut p, &[IAC, WILL, option]).1, [IAC, DO, option]);
            assert!(talk(&mut p, &[IAC, WILL, option]).1.is_empty());
            assert_eq!(talk(&mut p, &[IAC, WONT, option]).1, [IAC, DONT, option]);
        }
        assert!(talk(&mut p, &[IAC, WONT, 200, IAC, DONT, 200]).1.is_empty());
        // Xiu never shows to the server what the server sends.
        assert_eq!(talk(&mut p, &[IAC, DO, ECHO]).1, [IAC, WONT, ECHO]);
    }

    #[test]
    fn endless_talk_about_options_ends_on_this_side() {
        let mut p = Protocol::new((80, 24));
        let many = [IAC, DO, 200, IAC, WILL, 200].repeat(1000);
        let (text, answers) = talk(&mut p, &many);
        assert!(text.is_empty());
        assert_eq!(answers.len(), 2 * 3 * usize::from(REFUSALS));
        // One that asks whether somebody is there is always answered.
        let mark = [IAC, DO, TIMING_MARK].repeat(100);
        assert_eq!(talk(&mut p, &mark).1, [IAC, WONT, TIMING_MARK].repeat(100));
        talk(&mut p, &[IAC, DO, TERMINAL_TYPE]);
        let ask = [IAC, SB, 24, 1, IAC, SE].repeat(1000);
        assert_eq!(talk(&mut p, &ask).1.len(), 20 * usize::from(TYPES));
    }

    #[test]
    fn a_broken_or_huge_talk_about_an_option_is_not_kept_and_the_text_goes_on() {
        let mut p = Protocol::new((80, 24));
        talk(&mut p, &[IAC, DO, TERMINAL_TYPE]);
        // It never ends: what comes after the limit is text again.
        let huge = [&[IAC, SB, 24][..], &vec![b'x'; 100_000]].concat();
        let (text, answers) = talk(&mut p, &huge);
        assert!(answers.is_empty());
        assert_eq!(text.len(), 100_000 - SUB_LONGEST);
        assert!(p.sub.capacity() <= 2 * SUB_KEPT);
        // Another command inside ends it, and it was not whole.
        let broken = [&[IAC, SB, 24, 1, IAC, 241][..], b"on"].concat();
        assert_eq!(talk(&mut p, &broken), (b"on".to_vec(), Vec::new()));
        // One that is not asked for, that asks too much, or is about nothing.
        for sub in [&[24, 0, b'v'][..], &[24, 1, 1], &[24], &[], &[31, 1]] {
            let whole = [&[IAC, SB][..], sub, &[IAC, SE], b"on"].concat();
            assert_eq!(talk(&mut p, &whole), (b"on".to_vec(), Vec::new()));
        }
        // Commands that ask for nothing.
        let quiet: Vec<u8> = (241..=249).flat_map(|b| [IAC, b]).collect();
        assert_eq!(talk(&mut p, &quiet), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_doubled_iac_is_text_and_the_nul_behind_cr_is_not() {
        let mut p = Protocol::new((80, 24));
        let (text, _) = talk(&mut p, &[b'a', IAC, IAC, b'\r', 0, b'b', 0, b'\r']);
        assert_eq!(text, [b'a', IAC, b'\r', b'b', 0, b'\r']);
        assert_eq!(talk(&mut p, &[0, b'\n']).0, b"\r\n");
        // In binary everything is text.
        talk(&mut p, &[IAC, WILL, BINARY]);
        assert_eq!(talk(&mut p, &[b'\r', 0, IAC, IAC]).0, [b'\r', 0, IAC]);
    }

    #[test]
    fn lines_that_end_with_lf_alone_begin_at_the_left_until_the_server_knows_terminals() {
        let mut p = Protocol::new((80, 24));
        assert_eq!(
            talk(&mut p, b"220 mail\n\r\nready\n").0,
            b"220 mail\r\n\r\nready\r\n"
        );
        talk(&mut p, b"\x1b[m");
        assert_eq!(talk(&mut p, b"a\nb").0, b"a\nb");
        let mut p = Protocol::new((80, 24));
        talk(&mut p, &[IAC, WILL, GO_AHEAD]);
        assert_eq!(talk(&mut p, b"a\nb").0, b"a\nb");
    }

    #[test]
    fn the_size_is_told_when_it_is_wanted_and_when_it_changes() {
        let mut p = Protocol::new((80, 24));
        assert_eq!(p.resize((255, 24)), None);
        let (_, told) = talk(&mut p, &[IAC, DO, WINDOW_SIZE]);
        let expected = [IAC, WILL, 31, IAC, SB, 31, 0, IAC, IAC, 0, 24, IAC, SE];
        assert_eq!(told, expected);
        assert_eq!(p.resize((255, 24)), None);
        let expected = [IAC, SB, 31, 1, 0, IAC, IAC, IAC, IAC, IAC, SE];
        assert_eq!(p.resize((256, 65535)).unwrap(), expected);
        talk(&mut p, &[IAC, DONT, WINDOW_SIZE]);
        assert_eq!(p.resize((80, 24)), None);
    }

    #[test]
    fn enter_and_a_byte_of_255_are_sent_as_the_protocol_and_the_choice_say() {
        let mut p = Protocol::new((80, 24));
        let typed = [b'a', b'\r', IAC, b'\n'];
        for (enter, plain, binary) in [
            (Enter::Standard, &b"\r\n"[..], &b"\r"[..]),
            (Enter::CrLf, b"\r\n", b"\r\n"),
            (Enter::Cr, b"\r\0", b"\r"),
            (Enter::Lf, b"\n", b"\n"),
        ] {
            let whole = |end| [&b"a"[..], end, &[IAC, IAC, b'\n']].concat();
            talk(&mut p, &[IAC, DONT, BINARY]);
            assert_eq!(sent(&p, &typed, enter), whole(plain), "{enter:?}");
            talk(&mut p, &[IAC, DO, BINARY]);
            assert_eq!(sent(&p, &typed, enter), whole(binary), "{enter:?}");
        }
    }

    /// Whatever comes, in whatever parts, nothing breaks and the answers do not outgrow the questions.
    #[test]
    fn noise_is_survived() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut noise = Vec::new();
        for _ in 0..200_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            // Commands and options are frequent.
            noise.push(match seed % 5 {
                0 | 1 => 240 + (seed >> 32) as u8 % 16,
                2 => (seed >> 32) as u8 % 40,
                _ => (seed >> 32) as u8,
            });
        }
        let mut p = Protocol::new((80, 24));
        let (mut text, mut answers) = (0, 0);
        for part in noise.chunks(777) {
            let (t, a) = talk(&mut p, part);
            text += t.len();
            answers += a.len();
        }
        assert!(text <= 2 * noise.len());
        assert!(answers <= 5 * noise.len());
    }
}
