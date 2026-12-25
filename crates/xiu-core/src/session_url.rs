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
    DesktopFile(PathBuf),
    DesktopSsh { args: Vec<String> },
    Viewer(Url),
}

/// Never echo the client's input or disclose host filesystem details.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Syntax,
    Scheme,
    /// A shell takes no host, path or query.
    Refused,
}

pub fn resolve(url: &str) -> Result<Launch, Refusal> {
    if url.chars().any(char::is_control) || url.contains('\\') {
        return Err(Refusal::Syntax);
    }
    let (scheme, body) = url.split_once("://").ok_or(Refusal::Syntax)?;
    match scheme {
        "shell" if body.is_empty() => Ok(Launch::DesktopShell),
        "wsl" if body.is_empty() => Ok(Launch::Wsl),
        "shell" | "wsl" => Err(Refusal::Refused),
        "ssh" => ssh(body),
        "file" => {
            // This scheme takes a literal UTF-8 path, absolute or relative.
            // No authorities, escapes or URL-library dot-segment normalization.
            if body.is_empty() || body.starts_with("//") || body.contains(['?', '#', '%']) {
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

/// Also used to check restored SSH addresses before displaying them. Syntax
/// alone never authorizes a launch.
pub(crate) fn ssh_endpoint(body: &str) -> Result<(&str, &str, u16), Refusal> {
    fn valid(name: &str) -> bool {
        !name.is_empty()
            && !name.starts_with('-')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }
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
    if !valid(user) || !valid(host) {
        return Err(Refusal::Syntax);
    }
    Ok((user, host, port))
}

fn ssh(body: &str) -> Result<Launch, Refusal> {
    let (user, host, port) = ssh_endpoint(body)?;
    // Separate argv entries for a fixed program, never a shell command.
    let args = vec![
        "-p".into(),
        port.to_string(),
        "--".into(),
        format!("{user}@{host}"),
    ];
    Ok(Launch::DesktopSsh { args })
}

#[cfg(test)]
mod tests;
