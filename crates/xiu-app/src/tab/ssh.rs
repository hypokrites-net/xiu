//! OpenSSH owns peer verification and authentication. Admit no typeahead,
//! paste, mouse reports or emulator replies during its login dialogue.
//! The reader recognizes the client's English diagnostics, never stores a
//! transcript, and stops interpreting output as soon as login completes.

use super::{HostKind, Program, Starter, Tab};
use xiu_core::menu::{Identity, Reserved};
use xiu_core::question;
use xiu_pty::Ended;
use xiu_pty::lifecycle::Phase;
use xiu_pty::rules::Admit;

impl<'a> Program<'a> {
    /// The resolver alone supplies -p, the port, -- and the destination.
    /// Ignore config overrides (including proxy commands and reused masters).
    /// Use the local agent only. VERBOSE gives a positive login indication
    /// even for a quiet server with a key already in known_hosts.
    pub(crate) fn ssh(starter: &'a dyn Starter, options: &[String], endpoint: &[String]) -> Self {
        let mut args = [
            "-F",
            "none",
            "-oStrictHostKeyChecking=ask",
            "-oPreferredAuthentications=publickey",
            "-oIdentityFile=none",
            "-oLogLevel=VERBOSE",
        ]
        .map(String::from)
        .to_vec();
        args.extend_from_slice(options);
        args.extend_from_slice(endpoint);
        Self {
            starter,
            host: HostKind::Ssh,
            named: None,
            args,
        }
    }

    /// The same client with the same checks, asked for the other computer's files and not for a shell. It has a
    /// terminal of its own to ask in, so it may ask for a password there: Xiu passes on what is typed and keeps none.
    pub(crate) fn sftp(starter: &'a dyn Starter, endpoint: &[String]) -> Self {
        let mut program = Self::ssh(starter, &["-s".into()], endpoint);
        for arg in &mut program.args {
            if arg == "-oPreferredAuthentications=publickey" {
                arg.push_str(",keyboard-interactive,password");
            }
        }
        program.args.push(SUBSYSTEM.into());
        program.host = HostKind::Sftp;
        program
    }
}

/// What the server is asked to start.
const SUBSYSTEM: &str = "sftp";
/// How the client's words begin about a computer that it does not know.
const KEY_QUESTION: &str = "The authenticity of host '";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Verifying,
    Question,
    /// The client waits for a password or a code. Only on the way to files.
    Prompt,
    Ready,
    Changed,
    Refused,
    Error {
        during_login: bool,
    },
    Stopped,
}

// The ConPTY stream can include the local window title, colours and cursor
// controls even when the client has written a plain diagnostic.
#[derive(Default)]
enum Control {
    #[default]
    Text,
    Escape,
    Csi,
    String,
    Terminator,
}

impl Control {
    fn skip(&mut self, b: u8) -> bool {
        use Control::*;
        *self = match (&*self, b) {
            (Text, 0x1b) => Escape,
            (Text, _) => return false,
            (Escape, b'[') => Csi,
            (Escape, b']' | b'P' | b'_' | b'^') => String,
            (Csi, 0x40..=0x7e) => Text,
            (Csi, _) => Csi,
            (String | Terminator, 7) | (Terminator, b'\\') => Text,
            (String | Terminator, 0x1b) => Terminator,
            (String | Terminator, _) => String,
            _ => Text,
        };
        true
    }
}

pub(super) struct Handshake {
    endpoint: String,
    success_prefix: String,
    success_port: String,
    status: Status,
    // Bounded lookbehind for split reads, including ConPTY soft wraps.
    tail: String,
    control: Control,
    fingerprint: Option<String>,
    unknown: bool,
    accepts_digest: bool,
    line_start: bool,
    /// The question for the other computer's key was answered. It comes once: what looks like it later are words of the
    /// other computer.
    settled: bool,
    /// How the line begins that the client has not ended yet.
    open: String,
    /// The way to files: other ways to log in are offered, and a line that the client leaves open is a question.
    files: bool,
}

impl Handshake {
    pub(super) fn of(host: HostKind, args: &[String]) -> Option<Self> {
        let files = host == HostKind::Sftp;
        let args = &args[..args.len() - usize::from(files)];
        host.asks_with_ssh().then(|| Self {
            files,
            ..Self::new(args)
        })
    }

    fn new(args: &[String]) -> Self {
        // The final four entries come verbatim from session_url::resolve.
        let [.., _, port, _, peer] = args else {
            unreachable!("SSH endpoint")
        };
        let (_, host) = peer.split_once('@').expect("resolved SSH endpoint");
        Self {
            endpoint: format!("{peer}:{port}"),
            success_prefix: format!("Authenticated to {host} "),
            success_port: format!("]:{port})"),
            status: Status::Verifying,
            tail: String::new(),
            control: Control::Text,
            fingerprint: None,
            unknown: false,
            accepts_digest: false,
            line_start: true,
            settled: false,
            open: String::new(),
            files: false,
        }
    }

    fn ready(&self) -> bool {
        self.status == Status::Ready
    }

    // OpenSSH 8.x and newer differ in whether they print the method.
    // A hostname, partial line or arbitrary success phrase is insufficient.
    fn authenticated(&self) -> bool {
        let others: &[&str] = match self.files {
            true => &[" using \"password\".", " using \"keyboard-interactive\"."],
            false => &[],
        };
        let mut ways = [" using \"publickey\"."].iter().chain(others);
        let Some(line) = ways
            .find_map(|way| self.tail.strip_suffix(way))
            .or_else(|| self.tail.strip_suffix('.'))
        else {
            return false;
        };
        let Some((prefix, ip)) = line
            .strip_suffix(&self.success_port)
            .and_then(|s| s.rsplit_once("(["))
        else {
            return false;
        };
        peer_address(ip) && prefix.eq_ignore_ascii_case(&self.success_prefix)
    }

    fn read_fingerprint(&mut self) {
        if !self.unknown || self.fingerprint.is_some() {
            return;
        }
        // OpenSSH has used both "... is HASH." and "... is: HASH".
        let Some((before, digest)) = self.tail.rsplit_once("SHA256:") else {
            return;
        };
        if (before.ends_with(" key fingerprint is ") || before.ends_with(" key fingerprint is: "))
            && digest.len() == 43
            && digest
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
        {
            self.fingerprint = Some(format!("SHA256:{digest}"));
        }
    }

    /// Return the length of the prefix whose terminal replies must be
    /// discarded. A read can contain both the login and a remote query.
    pub(super) fn feed(&mut self, bytes: &[u8]) -> usize {
        if self.ready() {
            return 0;
        }
        if self.status == Status::Prompt {
            self.status = Status::Verifying;
        }
        let gated = self.read(bytes);
        // The question for the other computer's key begins with lines of its own, and is not answered here.
        let key = self.unknown || KEY_QUESTION.starts_with(&self.open);
        if self.files && self.status == Status::Verifying && !key {
            self.status = Status::Prompt;
        }
        gated
    }

    fn read(&mut self, bytes: &[u8]) -> usize {
        for (offset, &b) in bytes.iter().enumerate() {
            if !matches!(
                self.status,
                Status::Verifying | Status::Question | Status::Error { during_login: true }
            ) {
                break;
            }
            if self.control.skip(b) {
                continue;
            }
            if matches!(b, b'.' | b'\r' | b'\n') {
                self.read_fingerprint();
            }
            if matches!(b, b'\r' | b'\n') {
                self.line_start = true;
                self.open.clear();
                continue;
            }
            if !b.is_ascii_graphic() && b != b' ' {
                continue;
            }
            // Require the login diagnostic at a line boundary. Keep the
            // rest of a split warning intact across console soft wraps.
            if self.line_start && b == b'A' && !self.unknown {
                self.tail.clear();
            }
            self.line_start = false;
            if self.open.len() <= KEY_QUESTION.len() {
                self.open.push(char::from(b));
            }
            if self.tail.len() == 1024 {
                self.tail.drain(..512);
            }
            self.tail.push(char::from(b));
            let text = &self.tail;
            if text.ends_with("REMOTE HOST IDENTIFICATION HAS CHANGED")
                || text.ends_with("REVOKED HOST KEY DETECTED")
                || text.ends_with("POSSIBLE DNS SPOOFING DETECTED")
            {
                self.status = Status::Changed;
            } else if text.ends_with("Host key verification failed") {
                self.status = Status::Refused;
            } else if self.status == Status::Verifying {
                if !self.settled && text.ends_with(KEY_QUESTION) {
                    self.unknown = true;
                }
                let asks = text.ends_with(
                    "Are you sure you want to continue connecting (yes/no/[fingerprint])?",
                ) || text
                    .ends_with("Are you sure you want to continue connecting (yes/no)?");
                if asks && !self.settled {
                    self.accepts_digest = text.ends_with("[fingerprint])?");
                    self.status = Status::Question;
                } else if !self.unknown && b == b'.' && self.authenticated() {
                    self.status = Status::Ready;
                }
            }
            if matches!(
                self.status,
                Status::Changed | Status::Refused | Status::Ready
            ) {
                self.tail.clear();
                self.fingerprint = None;
                if self.ready() {
                    return offset + 1;
                }
            }
        }
        bytes.len()
    }

    fn stop(&mut self, how: Option<Ended>) {
        self.fingerprint = None;
        if !matches!(
            self.status,
            Status::Changed | Status::Refused | Status::Error { .. }
        ) {
            // 255 alone also covers transport and authentication errors.
            // Never infer a host-key change from a status code.
            self.status = if matches!(how, Some(Ended::Exit(255) | Ended::Status(255))) {
                // On an early exit the reader can still have a key warning
                // to drain. Once logged in the remote shell never gets to
                // manufacture a key warning, even during shutdown.
                Status::Error {
                    during_login: matches!(
                        self.status,
                        Status::Verifying | Status::Question | Status::Prompt
                    ),
                }
            } else {
                Status::Stopped
            };
        }
    }
}

impl Tab {
    pub(crate) fn ssh_status(&self) -> Option<&'static str> {
        Some(match self.ssh? {
            Status::Verifying => "verifying",
            Status::Question => "check key",
            Status::Prompt => "asks",
            Status::Changed => "key changed",
            Status::Refused => "key refused",
            Status::Error { .. } => "SSH error",
            Status::Stopped => "ended",
            Status::Ready => "running",
        })
    }

    pub(super) fn stop_ssh(&self, how: Option<Ended>) {
        if self.ssh.is_some() {
            self.state.with(|s| {
                if let Some(ssh) = &mut s.ssh {
                    ssh.stop(how);
                }
            });
        }
    }

    pub(super) fn asking_ssh(&self) -> bool {
        self.widget
            .as_ref()
            .is_some_and(|m| m.identity == Identity::Reserved(Reserved::SshKey))
    }

    pub(super) fn sync_ssh(&mut self) {
        if self.ssh.is_none() {
            return;
        }
        let (status, question) = self.state.with(|s| {
            let ssh = s.ssh.as_ref().unwrap();
            let question = (ssh.status == Status::Question && self.widget.is_none())
                .then(|| question::ssh_key(&ssh.endpoint, ssh.fingerprint.as_deref()));
            (ssh.status, question)
        });
        self.chrome_dirty |= self.ssh != Some(status);
        self.ssh = Some(status);
        let ask = status == Status::Question
            && !self.failed
            && self.life.phase() == Phase::Running
            && self.close.is_none();
        if ask && let Some(menu) = question {
            self.show_widget(menu);
        } else if !ask && self.asking_ssh() {
            self.clear_widget();
        }
    }

    /// Only the one presented host question can answer OpenSSH. Even an
    /// affirmative answer leaves input closed until successful login.
    pub(super) fn answer_ssh(&mut self, trust: bool) {
        if self.close.is_some() || self.failed || self.life.phase() != Phase::Running {
            return;
        }
        self.state.with(|s| {
            let Some(ssh) = &mut s.ssh else { return };
            if ssh.status != Status::Question || (trust && ssh.fingerprint.is_none()) {
                return;
            }
            // Bind acceptance to the displayed digest on clients that can
            // compare it. Legacy prompts accept only the two literal answers.
            let answer = if !trust {
                "no"
            } else if ssh.accepts_digest {
                ssh.fingerprint.as_deref().unwrap()
            } else {
                "yes"
            };
            if self.session.key(format!("{answer}\r").as_bytes()) == Admit::Queued {
                ssh.status = if trust {
                    Status::Verifying
                } else {
                    Status::Refused
                };
                ssh.fingerprint = None;
                ssh.unknown = false;
                ssh.settled = true;
                ssh.line_start = true;
                ssh.open.clear();
                ssh.tail.clear();
            }
        });
        self.sync_ssh();
    }
}

/// The peer OpenSSH prints: an IP address, where a link-local IPv6 one carries
/// its zone (`fe80::1%eth0`, `fe80::1%12`), which `IpAddr` does not parse.
fn peer_address(ip: &str) -> bool {
    match ip.split_once('%') {
        None => ip.parse::<std::net::IpAddr>().is_ok(),
        Some((addr, zone)) => {
            !zone.is_empty()
                && zone
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && addr.parse::<std::net::Ipv6Addr>().is_ok()
        }
    }
}
