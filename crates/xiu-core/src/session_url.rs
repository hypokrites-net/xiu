//! Session URLs. Only call from a typed action. Never extract a session from a query string.
//! Resolution does no DNS lookup, network I/O, process creation or dispatch.

#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;
use url::Url;

/// The viewer gets the whole HTTPS URL as data, even if it contains another URL as
/// a parameter.
#[derive(Debug)]
pub enum Launch {
    DesktopShell,
    Wsl,
    /// A folder or a file of this computer. The empty path is the list of its drives.
    DesktopFile(PathBuf),
    DesktopSsh {
        args: Vec<String>,
    },
    /// The folders of another computer over SSH.
    Sftp {
        /// The last arguments of the SSH client, as those of [`Launch::DesktopSsh`].
        args: Vec<String>,
        /// Absolute, or empty for where one is after the login.
        path: String,
        /// The address asked for a folder that this computer attaches, `sshfs://`.
        attach: bool,
    },
    /// The folders of an FTP server. An IPv6 address without its brackets.
    Ftp {
        user: Option<String>,
        host: String,
        port: u16,
        path: String,
    },
    /// An IPv6 address without its brackets.
    Telnet {
        host: String,
        port: u16,
    },
    /// The shares of another computer, as the system itself reaches them.
    Share {
        computer: String,
        /// `/share/folder`, or empty for the list of its shares.
        path: String,
    },
    Viewer(Url),
}

/// Never echo the client's input or disclose host filesystem details.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Syntax,
    Scheme,
    /// A shell takes no host, path or query.
    Refused,
    /// An address with a password in it, or a telnet one with a name.
    Login,
    /// `ftps://`, which needs a library that Xiu does not have.
    Secure,
}

/// The port of FTP where none is given.
pub const FTP_PORT: u16 = 21;

pub fn resolve(url: &str) -> Result<Launch, Refusal> {
    if url.chars().any(char::is_control) {
        return Err(Refusal::Syntax);
    }
    // `\\computer\share\folder` is another way to write the address of a share, and nothing else.
    if let Some(rest) = url.strip_prefix(r"\\")
        && !rest.contains('/')
    {
        return share(&rest.replace('\\', "/"));
    }
    if url.contains('\\') {
        return Err(Refusal::Syntax);
    }
    let (scheme, body) = url.split_once("://").ok_or(Refusal::Syntax)?;
    match scheme {
        "shell" if body.is_empty() => Ok(Launch::DesktopShell),
        "wsl" if body.is_empty() => Ok(Launch::Wsl),
        "shell" | "wsl" => Err(Refusal::Refused),
        "ssh" => ssh(body),
        "telnet" => {
            let (host, port) = crate::telnet::endpoint(body)?;
            let host = host.to_owned();
            Ok(Launch::Telnet { host, port })
        }
        // Another way to write a path on a drive: `ntfs://C/folder`.
        #[cfg(windows)]
        "ntfs" => {
            let (drive, path) = body.split_once('/').unwrap_or((body, ""));
            let letter = drive.strip_suffix(':').unwrap_or(drive);
            match letter.as_bytes() {
                [] if path.is_empty() => resolve("file://"),
                [c] if c.is_ascii_alphabetic() => resolve(&format!("file:///{letter}:/{path}")),
                _ => Err(Refusal::Syntax),
            }
        }
        "sftp" | "sshfs" => {
            let (login, path) = remote_path(body)?;
            if login
                .split_once('@')
                .is_some_and(|(user, _)| user.contains(':'))
            {
                return Err(Refusal::Login);
            }
            let (user, host, port) = ssh_endpoint(login)?;
            Ok(Launch::Sftp {
                args: ssh_args(user, host, port),
                path,
                attach: scheme == "sshfs",
            })
        }
        "ftp" => {
            let (login, path) = remote_path(body)?;
            let (user, host) = ftp_endpoint(login)?;
            let (host, port) = crate::telnet::endpoint_or(host, FTP_PORT)?;
            Ok(Launch::Ftp {
                user: user.map(str::to_owned),
                host: host.to_owned(),
                port,
                path,
            })
        }
        "ftps" => Err(Refusal::Secure),
        "smb" => share(body),
        "file" => {
            // This scheme takes a literal UTF-8 path, absolute or relative.
            // No authorities, escapes or URL-library dot-segment normalization.
            if body.starts_with("//") || body.contains(['?', '#', '%']) {
                return Err(Refusal::Syntax);
            }
            #[cfg(windows)]
            let body = match body.strip_prefix('/') {
                Some(path) if Path::new(path).is_absolute() => path,
                _ => body,
            };
            Ok(Launch::DesktopFile(body.into()))
        }
        "https" => {
            let authority = body.split(['/', '?', '#']).next().unwrap_or_default();
            if authority.is_empty()
                || authority.contains('@')
                || url.chars().any(char::is_whitespace)
            {
                return Err(Refusal::Syntax);
            }
            let parsed = Url::parse(url).map_err(|_| Refusal::Syntax)?;
            parsed.host().ok_or(Refusal::Syntax)?;
            Ok(Launch::Viewer(parsed))
        }
        _ => Err(Refusal::Scheme),
    }
}

/// Whether this can be the name of a computer that has shares: a name or an address in numbers, never a path.
pub fn is_computer(name: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    let first = name.as_bytes().first();
    let begins = first.is_some_and(u8::is_ascii_alphanumeric);
    begins && name.len() <= 253 && name.bytes().all(plain)
}

/// Whether this can be one step of the way into a share: a share or a folder in it, as Windows names them.
pub fn is_share_step(step: &str) -> bool {
    !step.is_empty()
        && step.len() <= 255
        && !matches!(step, "." | "..")
        && !step.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !step.chars().any(char::is_control)
}

/// What follows `smb://`. Who signs in is the system's matter: no name and no password stands in the address, and
/// no port, because the system's own way to a share takes none.
fn share(body: &str) -> Result<Launch, Refusal> {
    let (computer, path) = remote_path(body)?;
    if let Some((user, _)) = computer.rsplit_once('@') {
        let secret = user.contains([':', ';']);
        return Err(if secret {
            Refusal::Login
        } else {
            Refusal::Syntax
        });
    }
    let path = path.trim_end_matches('/');
    if !is_computer(computer) || !path.split('/').skip(1).all(is_share_step) {
        return Err(Refusal::Syntax);
    }
    Ok(Launch::Share {
        computer: computer.to_owned(),
        path: path.to_owned(),
    })
}

/// What stands before the first `/`, and the literal path from it on: absolute, or empty where there is none.
fn remote_path(body: &str) -> Result<(&str, String), Refusal> {
    let (login, path) = body.split_at(body.find('/').unwrap_or(body.len()));
    // Not in the path either: with a `/` in a password it is there that the rest of it stands.
    if !login.contains('@') && path.contains('@') && login.contains(':') {
        return Err(Refusal::Login);
    }
    if path.starts_with("//") || path.contains(['?', '#', '%']) {
        return Err(Refusal::Syntax);
    }
    if path.split('/').any(|step| matches!(step, "." | "..")) {
        return Err(Refusal::Syntax);
    }
    Ok((login, path.to_owned()))
}

/// The name of who logs in, if there is one, and the rest.
fn ftp_endpoint(login: &str) -> Result<(Option<&str>, &str), Refusal> {
    let Some((user, host)) = login.rsplit_once('@') else {
        return Ok((None, login));
    };
    if user.contains([':', '@']) {
        return Err(Refusal::Login);
    }
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-+".contains(&b);
    if user.is_empty() || user.len() > 128 || !user.bytes().all(plain) {
        return Err(Refusal::Syntax);
    }
    Ok((Some(user), host))
}

/// Also used to check a restored address of another computer before displaying it: none with a password passes.
pub(crate) fn remote_is_valid(url: &str) -> bool {
    let far = [
        "ssh://",
        "sftp://",
        "sshfs://",
        "ftp://",
        "telnet://",
        "smb://",
    ];
    // A share can be written without a scheme, too.
    let far = far.iter().any(|scheme| url.starts_with(scheme)) || url.starts_with(r"\\");
    !far || resolve(url).is_ok()
}

/// Whether an SSH address can name this user or this computer.
pub fn is_ssh_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Also used to check restored SSH addresses before displaying them. Syntax
/// alone never authorizes a launch.
pub fn ssh_endpoint(body: &str) -> Result<(&str, &str, u16), Refusal> {
    let (user, endpoint) = body.split_once('@').ok_or(Refusal::Syntax)?;
    let (host, port) = match endpoint.split_once(':') {
        Some((host, digits)) => {
            let port = digits.parse::<u16>().map_err(|_| Refusal::Syntax)?;
            if port == 0 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Refusal::Syntax);
            }
            (host, port)
        }
        None => (endpoint, 22),
    };
    if !is_ssh_name(user) || !is_ssh_name(host) {
        return Err(Refusal::Syntax);
    }
    Ok((user, host, port))
}

fn ssh(body: &str) -> Result<Launch, Refusal> {
    let (user, host, port) = ssh_endpoint(body)?;
    let args = ssh_args(user, host, port);
    Ok(Launch::DesktopSsh { args })
}

/// Separate argv entries for a fixed program, never a shell command.
fn ssh_args(user: &str, host: &str, port: u16) -> Vec<String> {
    vec![
        "-p".into(),
        port.to_string(),
        "--".into(),
        format!("{user}@{host}"),
    ]
}

#[cfg(test)]
mod tests;
