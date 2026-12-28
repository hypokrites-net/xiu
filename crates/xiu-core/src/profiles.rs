//! One user's session preferences. No credentials, file access or cached launch
//! plans. Even a profile read from the kept file must pass the resolver on every use.

use crate::grid::{Console, ConsoleStyle, DEFAULT_SIZE, MAX_SIZE, MIN_SIZE};
use crate::session_url::{Launch, Refusal, resolve};
use std::fmt::Write;
use xiu_command::ProfileRequest;
use xiu_term::{layout::Layout, scrollback::ROWS_MAX};

mod args;
mod edits;
mod program;

pub(crate) use edits::Edits;
pub use program::{NewStart, Offer};

const LIMIT: usize = 64;
/// Named columns. An older Xiu keeps them, says that it ignores them and starts the usual shell.
const PROGRAM: &str = "program";
const PROGRAM_ARGS: &str = "program-args";
const OPACITY: &str = "opacity";
const UNKNOWN: &str = "Profile unknown";
const TOO_LARGE: &str = "Too many or too long profiles to keep";

/// The same public refusals for editing a URL and opening it. No untrusted
/// address or local filesystem detail appears in the diagnostic.
pub fn resolve_url(url: &str) -> Result<Launch, &'static str> {
    resolve(url).map_err(|reason| match reason {
        Refusal::Scheme => "Unknown session URL scheme",
        Refusal::Syntax => "Invalid session URL",
        Refusal::Refused => "Session URL refused",
        Refusal::Login => {
            "An address takes no password, and a telnet one no name: type them in the tab when asked"
        }
        Refusal::Secure => {
            "ftps is not there: this Xiu has no library for its certificates. Use sftp:// if the server has it"
        }
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub url: String,
    /// The program that `shell://` starts: its full path or a name found in PATH. Empty is this
    /// account's shell.
    pub program: String,
    /// The words for `program`. Without one, startup switches only: the shell, WSL and the SSH
    /// destination come from the URL.
    pub args: Vec<String>,
    /// Empty selects the starter's usual working directory.
    pub folder: String,
    pub layout: Layout,
    /// Empty follows the window scheme.
    pub scheme: String,
    pub scrollback: usize,
    pub bell: bool,
    /// A family name to match against available faces, never a font source.
    pub font: Option<String>,
    pub size: Option<u16>,
    pub style: ConsoleStyle,
    /// The window's ground in percent while a tab of this profile is shown. None follows the
    /// window's own value.
    pub opacity: Option<u8>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "default".into(),
            url: "shell://".into(),
            program: String::new(),
            args: Vec::new(),
            folder: String::new(),
            layout: Layout::System,
            scheme: String::new(),
            scrollback: ROWS_MAX,
            bell: true,
            font: None,
            size: None,
            style: ConsoleStyle::default(),
            opacity: None,
        }
    }
}

/// Terminal colour choices alongside the existing animated window schemes.
/// The emulator keeps these defaults for palette resets and restarts.
pub const PALETTES: [&str; 2] = ["amber", "ice"];

impl Profile {
    pub fn console(&self) -> Console {
        Console {
            font: self.font.clone(),
            size: self.size.unwrap_or(DEFAULT_SIZE),
            style: self.style,
        }
    }

    pub fn theme(&self) -> xiu_term::Theme {
        let mut theme = xiu_term::Theme::default();
        let (fg, bg, cursor) = match self.scheme.as_str() {
            "amber" => ([255, 209, 132], [29, 21, 14], [255, 170, 67]),
            "ice" => ([201, 233, 255], [12, 25, 38], [113, 221, 247]),
            _ => return theme,
        };
        theme.fg = fg;
        theme.bg = bg;
        theme.cursor = cursor;
        theme.ansi[0] = bg;
        theme.ansi[7] = fg;
        theme.ansi[15] = [255, 255, 255];
        theme
    }
}

fn check_name(name: &str) -> Result<(), &'static str> {
    if matches!(name, "" | "." | ".." | "-")
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err("Use a short profile name with letters, digits, dots, hyphens or underscores");
    }
    Ok(())
}

// No row/field delimiters, terminal controls or bidi overrides in a setting.
fn clean(text: &str) -> bool {
    !text.chars().any(|c| {
        c.is_control() || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}

fn bell(value: &str) -> Option<bool> {
    match value {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn rows(value: &str) -> Option<usize> {
    value.parse().ok().filter(|n| *n <= ROWS_MAX)
}

// Keep family names portable across machines. No filename extension, path,
// URI, CSS list, quoting, controls or implicit host lookup in a setting.
fn family(value: &str) -> bool {
    value.len() <= 128
        && value.trim() == value
        && value.chars().any(char::is_alphanumeric)
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '+' | '(' | ')'))
}

fn number(value: &str) -> Option<u16> {
    if value.bytes().all(|b| b.is_ascii_digit()) {
        value.parse().ok()
    } else {
        None
    }
}

/// Accept a multiplier or whole percent in the editor. The codec uses
/// hundredths throughout so rounding cannot admit an out-of-range value.
fn line_height(value: &str) -> Option<u16> {
    match value.split_once('.') {
        Some((whole @ ("1" | "2"), fraction)) if (1..=2).contains(&fraction.len()) => {
            let units = number(fraction)? * if fraction.len() == 1 { 10 } else { 1 };
            Some(100 * number(whole)? + units)
        }
        Some(_) => None,
        None if matches!(value, "1" | "2") => Some(100 * number(value)?),
        None => number(value),
    }
}

fn size(value: &str) -> Option<u16> {
    number(value).filter(|n| (MIN_SIZE..=MAX_SIZE).contains(n))
}

fn opacity(value: &str) -> Option<u8> {
    number(value)
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| xiu_command::Opacity::in_range(*n))
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

#[derive(Clone, Debug, Eq)]
pub struct Profiles {
    entries: Vec<Profile>,
    default: String,
    startup: Vec<String>,
    /// Named `key=value` columns this version does not know, per profile name.
    /// Kept so an older build saving the pair never loses a newer build's
    /// settings, and otherwise ignored.
    extras: Vec<(String, Vec<String>)>,
    // Fixed field labels only. Diagnostics are neither saved nor edits.
    ignored: Vec<&'static str>,
    // Changes not yet taken by the store. Neither saved nor compared.
    edits: Edits,
}

impl PartialEq for Profiles {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
            && self.default == other.default
            && self.startup == other.startup
            && self.extras == other.extras
    }
}

impl Default for Profiles {
    fn default() -> Self {
        let profile = Profile::default();
        Self {
            default: profile.name.clone(),
            entries: vec![profile],
            startup: Vec::new(),
            extras: Vec::new(),
            ignored: Vec::new(),
            edits: Edits::default(),
        }
    }
}

impl Profiles {
    /// Summarize a whole restore without echoing untrusted fields or values.
    pub fn load_notice(&self) -> Option<String> {
        (!self.ignored.is_empty())
            .then(|| format!("Ignored profile settings ({})", self.ignored.join(", ")))
    }

    pub fn get(&self, name: &str) -> Option<&Profile> {
        self.entries.iter().find(|p| p.name == name)
    }

    pub fn all(&self) -> &[Profile] {
        &self.entries
    }

    pub fn default_name(&self) -> &str {
        &self.default
    }

    /// The sessions that open in front of the console. Empty means the console alone, except that a default
    /// profile whose shell the console cannot run opens too. Repetitions are deliberate.
    pub fn startup(&self) -> &[String] {
        &self.startup
    }

    fn list(&self) -> String {
        let mut text = String::new();
        for p in &self.entries {
            let mark = if p.name == self.default {
                " (default)"
            } else {
                ""
            };
            write!(text, "{}{mark}  {}", p.name, p.url).unwrap();
            if let Some(command) = p.command() {
                write!(text, "  {command}").unwrap();
            }
            text.push('\n');
        }
        let startup = if self.startup.is_empty() {
            "none".into()
        } else {
            self.startup.join(",")
        };
        write!(text, "Startup tabs  {startup}").unwrap();
        text
    }

    pub(crate) fn show(&self, name: &str) -> Result<String, &'static str> {
        let p = self.get(name).ok_or(UNKNOWN)?;
        Ok(format!(
            "name {}\nurl {}\nprogram {}\nargs {}\nfolder {}\nlayout {}\nscheme {}\nscrollback {}\nbell {}\ndefault {}\nstartup {}\nfont {}\nsize {}\nline-height {}\nletter-spacing {}\npadding {}\nopacity {}",
            p.name,
            p.url,
            if p.program.is_empty() {
                "-"
            } else {
                &p.program
            },
            p.args_text(),
            if p.folder.is_empty() { "-" } else { &p.folder },
            p.layout.name(),
            if p.scheme.is_empty() { "-" } else { &p.scheme },
            p.scrollback,
            on_off(p.bell),
            on_off(p.name == self.default),
            if self.startup.is_empty() {
                "-".into()
            } else {
                self.startup.join(",")
            },
            p.font.as_deref().unwrap_or("-"),
            p.size.map_or_else(|| "-".into(), |n| n.to_string()),
            p.style.line_height,
            p.style.letter_spacing,
            p.style.padding,
            p.opacity.map_or_else(|| "-".into(), |n| n.to_string()),
        ))
    }

    /// Commit the entire edit or none of it, including references affected
    /// by a rename and the storage limit after JSON encoding.
    pub(crate) fn apply(
        &mut self,
        request: ProfileRequest<'_>,
        schemes: &[(String, String)],
    ) -> Result<(String, bool), &'static str> {
        use ProfileRequest::*;
        let mut next = self.clone();
        let message = match request {
            List => return Ok((self.list(), false)),
            Show(name) => return Ok((self.show(name)?, false)),
            New(name, url) => {
                check_name(name)?;
                if self.get(name).is_some() {
                    return Err("Profile name in use");
                }
                if self.entries.len() >= LIMIT {
                    return Err("Already have 64 profiles");
                }
                let url = url.unwrap_or("shell://");
                resolve_url(url)?;
                next.entries.push(Profile {
                    name: name.into(),
                    url: url.into(),
                    ..Profile::default()
                });
                "Profile created"
            }
            Delete(name) => {
                let at = self
                    .entries
                    .iter()
                    .position(|p| p.name == name)
                    .ok_or(UNKNOWN)?;
                if self.default == name || self.startup.iter().any(|n| n == name) {
                    return Err("Change the default or startup tabs before deleting this profile");
                }
                next.entries.remove(at);
                next.extras.retain(|(n, _)| n != name);
                "Profile deleted"
            }
            Set(name, field, value) => {
                next.set(name, field, value, schemes)?;
                "Profile updated"
            }
        };
        next.check()?;
        let changed = next != *self;
        if changed {
            next.record(request, self);
        }
        *self = next;
        Ok((message.into(), changed))
    }

    /// Makes the session of profile `name` what `offer` says, in one edit.
    pub(crate) fn choose(&mut self, name: &str, offer: &Offer) -> Result<bool, &'static str> {
        let mut next = self.clone();
        let p = next.entry(name).ok_or(UNKNOWN)?;
        let before = Offer::of(p);
        offer.give(p);
        next.check()?;
        let changed = next != *self;
        if changed {
            next.record_choice(name, before);
        }
        *self = next;
        Ok(changed)
    }

    fn entry(&mut self, name: &str) -> Option<&mut Profile> {
        self.entries.iter_mut().find(|p| p.name == name)
    }

    /// Whether this can be kept as a whole.
    fn check(&self) -> Result<(), &'static str> {
        self.validate()?;
        if !fits_pair(&self.encode()) {
            return Err(TOO_LARGE);
        }
        Ok(())
    }

    fn set(
        &mut self,
        name: &str,
        field: &str,
        value: &str,
        schemes: &[(String, String)],
    ) -> Result<(), &'static str> {
        let p = self
            .entries
            .iter_mut()
            .find(|p| p.name == name)
            .ok_or(UNKNOWN)?;
        match field {
            "name" => {
                check_name(value)?;
                p.name = value.into();
                let extras = self.extras.iter_mut().map(|(n, _)| n);
                for n in self
                    .startup
                    .iter_mut()
                    .chain([&mut self.default])
                    .chain(extras)
                {
                    if n == name {
                        *n = value.into();
                    }
                }
            }
            "url" => {
                // A save checks the current table. No authority or plan is retained.
                resolve_url(value)?;
                p.url = value.into();
            }
            "program" if value == "-" => {
                // Its words mean nothing to the shell that starts instead.
                if !std::mem::take(&mut p.program).is_empty() {
                    p.args.clear();
                }
            }
            "program" => {
                p.program = program::parse(value, cfg!(windows))?;
            }
            "args" => p.args = args::parse(value)?,
            "folder" => {
                p.folder = if value == "-" {
                    String::new()
                } else {
                    value.into()
                }
            }
            "layout" => p.layout = Layout::parse(value).ok_or("Unknown keyboard layout")?,
            "scheme" if value == "-" => p.scheme.clear(),
            "scheme" if PALETTES.contains(&value) => value.clone_into(&mut p.scheme),
            "scheme" => {
                let (found, _) = schemes
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(value))
                    .ok_or("Unknown colour scheme")?;
                p.scheme.clone_from(found);
            }
            "scrollback" => {
                p.scrollback = rows(value).ok_or("Scrollback must be 0 to 10000 rows")?
            }
            "bell" => p.bell = bell(value).ok_or("Bell must be on or off")?,
            "font" => p.font = (value != "-").then(|| value.into()),
            "size" if value == "-" => p.size = None,
            "size" => p.size = Some(number(value).ok_or("Size must be 8 to 64 px")?),
            "line-height" => {
                p.style.line_height = line_height(value).ok_or("Use 1.00 to 2.00 or 100 to 200")?
            }
            "letter-spacing" => {
                p.style.letter_spacing = number(value).ok_or("Letter spacing must be 0 to 16 px")?
            }
            "padding" => p.style.padding = number(value).ok_or("Padding must be 0 to 64 px")?,
            "opacity" if value == "-" => p.opacity = None,
            "opacity" => {
                p.opacity = Some(opacity(value).ok_or("Opacity must be 30 to 100 percent")?)
            }
            "default" if value == "on" => self.default = name.into(),
            "default" => return Err("Use default on to select the default profile"),
            "startup" if value == "-" => self.startup.clear(),
            "startup" => {
                self.startup = value
                    .split(',')
                    .take(LIMIT + 1)
                    .map(str::to_owned)
                    .collect()
            }
            _ => return Err("Unknown profile field (help profile set lists the fields)"),
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), &'static str> {
        for (i, p) in self.entries.iter().enumerate() {
            check_name(&p.name)?;
            if self.entries[..i].iter().any(|other| other.name == p.name) {
                return Err("Profile name in use");
            }
            if !p.url.contains("://") || !clean(&p.url) || !clean(&p.folder) || !clean(&p.scheme) {
                return Err("Invalid profile text");
            }
            if p.font.as_deref().is_some_and(|f| !family(f)) {
                return Err("Use a font family name of up to 128 bytes");
            }
            if p.size.is_some_and(|n| !(MIN_SIZE..=MAX_SIZE).contains(&n)) {
                return Err("Size must be 8 to 64 px");
            }
            if !p.style.valid() {
                return Err("Use line height 100–200%, spacing 0–16 px and padding 0–64 px");
            }
            // Reject embedded credentials even in older kept data before
            // list, show or the settings screen can display the URL.
            if !crate::session_url::remote_is_valid(&p.url) {
                return Err("Invalid session URL");
            }
            if !p.program.is_empty() {
                if p.url != "shell://" {
                    return Err(program::ONLY_SHELL);
                }
                if !program::valid(&p.program) {
                    return Err("Invalid profile text");
                }
            }
            p.validate_args()?;
        }
        if self.startup.len() > LIMIT {
            return Err("At most 64 startup tabs");
        }
        if self.get(&self.default).is_none() || self.startup.iter().any(|n| self.get(n).is_none()) {
            return Err(UNKNOWN);
        }
        Ok(())
    }

    /// Compact, versioned text, one row a line. Tabs and newlines
    /// cannot occur in values, and profile names cannot contain commas.
    pub fn encode(&self) -> String {
        // Version 3 has the column of switches before the style, which version 2 has in its place.
        // The words of a program go into a named column: an older Xiu takes only switches here.
        let args = self
            .entries
            .iter()
            .any(|p| p.program.is_empty() && !p.args.is_empty());
        let value = self.encode_version(args, true);
        // A full v1 or 1+args pair can have no room for the extra columns. Preserve
        // its ability to round-trip and shrink without dropping any fields.
        if !fits_pair(&value)
            && self
                .entries
                .iter()
                .all(|p| p.font.is_none() && p.size.is_none() && p.style == ConsoleStyle::default())
        {
            return self.encode_version(args, false);
        }
        value
    }

    fn encode_version(&self, with_args: bool, style: bool) -> String {
        let version = match (with_args, style) {
            (false, false) => "1",
            (true, false) => "1+args",
            (false, true) => "2",
            (true, true) => "3",
        };
        let mut value = format!("{version}\t{}\t{}", self.default, self.startup.join(","));
        for p in &self.entries {
            write!(
                value,
                "\n{}\t{}\t{}\t{}\t{}\t{}\t{}",
                p.name,
                p.url,
                p.folder,
                p.layout.name(),
                p.scheme,
                p.scrollback,
                on_off(p.bell)
            )
            .unwrap();
            if with_args {
                let args = if p.program.is_empty() {
                    p.args_text()
                } else {
                    "-".into()
                };
                write!(value, "\t{args}").unwrap();
            }
            if style {
                write!(
                    value,
                    "\t{}\t{}\t{}\t{}\t{}",
                    p.font.as_deref().unwrap_or_default(),
                    p.size.map(|n| n.to_string()).unwrap_or_default(),
                    p.style.line_height,
                    p.style.letter_spacing,
                    p.style.padding,
                )
                .unwrap();
            }
            if !p.program.is_empty() {
                write!(value, "\t{PROGRAM}={}", p.program).unwrap();
                if !p.args.is_empty() {
                    write!(value, "\t{PROGRAM_ARGS}={}", p.args_text()).unwrap();
                }
            }
            if let Some(percent) = p.opacity {
                write!(value, "\t{OPACITY}={percent}").unwrap();
            }
            if let Some((_, extra)) = self.extras.iter().find(|(n, _)| *n == p.name) {
                for column in extra {
                    write!(value, "\t{column}").unwrap();
                }
            }
        }
        value
    }

    /// Whether a later Xiu wrote `value`: a plain version number above those known here.
    pub(crate) fn newer(value: &str) -> bool {
        let version = value.split(['\t', '\n']).next().unwrap_or_default();
        version.bytes().all(|b| b.is_ascii_digit()) && version.parse::<u32>().is_ok_and(|n| n > 3)
    }

    /// Check structure and references only. A setting is portable data, never
    /// permission to launch a session or even to inspect a host path here.
    pub fn decode(value: &str) -> Option<Self> {
        if !fits_pair(value) {
            return None;
        }
        let mut lines = value.strip_prefix('\u{feff}').unwrap_or(value).split('\n');
        let (version, header) = lines.next()?.split_once('\t')?;
        let (with_args, style) = match version {
            "1" => (false, false),
            "1+args" => (true, false),
            "2" => (false, true),
            "3" => (true, true),
            _ => return None,
        };
        let (default, startup) = header.split_once('\t')?;
        let mut profiles = Self {
            entries: Vec::new(),
            default: default.into(),
            startup: if startup.is_empty() {
                Vec::new()
            } else {
                startup.split(',').map(str::to_owned).collect()
            },
            extras: Vec::new(),
            ignored: Vec::new(),
            edits: Edits::default(),
        };
        let fallback = Profile::default();
        let mut ignored = |field| {
            if !profiles.ignored.contains(&field) {
                profiles.ignored.push(field);
            }
        };
        for line in lines {
            if profiles.entries.len() >= LIMIT {
                return None;
            }
            let mut fields = line.split('\t');
            let mut profile = Profile {
                name: fields.next()?.into(),
                url: fields.next()?.into(),
                folder: fields.next()?.into(),
                // A wrong-typed or out-of-range value falls back for that key only.
                layout: Layout::parse(fields.next()?).unwrap_or_else(|| {
                    ignored("layout");
                    fallback.layout
                }),
                scheme: fields.next()?.into(),
                scrollback: rows(fields.next()?).unwrap_or_else(|| {
                    ignored("scrollback");
                    fallback.scrollback
                }),
                bell: bell(fields.next()?).unwrap_or_else(|| {
                    ignored("bell");
                    fallback.bell
                }),
                args: if with_args {
                    args::parse(fields.next()?).ok()?
                } else {
                    Vec::new()
                },
                program: String::new(),
                font: None,
                size: None,
                style: ConsoleStyle::default(),
                opacity: None,
            };
            if style {
                let font = fields.next()?;
                profile.font = (!font.is_empty() && family(font)).then(|| font.into());
                if !font.is_empty() && profile.font.is_none() {
                    ignored("font");
                }
                let px = fields.next()?;
                profile.size = size(px);
                if !px.is_empty() && profile.size.is_none() {
                    ignored("size");
                }
                let d = ConsoleStyle::default();
                let mut field = |name, ok: fn(u16) -> bool, d: u16| {
                    fields.next().map(|v| {
                        number(v).filter(|n| ok(*n)).unwrap_or_else(|| {
                            ignored(name);
                            d
                        })
                    })
                };
                profile.style = ConsoleStyle {
                    line_height: field("line-height", |n| (100..=200).contains(&n), d.line_height)?,
                    letter_spacing: field("letter-spacing", |n| n <= 16, d.letter_spacing)?,
                    padding: field("padding", |n| n <= 64, d.padding)?,
                };
            }
            // Trailing columns are named. A bare column means the row shifted.
            let mut extra = Vec::new();
            let mut program = None;
            let mut words = Some(Vec::new());
            for column in fields {
                let (key, value) = column.split_once('=')?;
                if key.is_empty()
                    || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                    || !clean(value)
                {
                    return None;
                }
                match key {
                    // Read once into the current column; the next save drops it.
                    "font-size" => {
                        profile.size = profile.size.or_else(|| size(value));
                        if profile.size.is_none() {
                            ignored("font-size");
                        }
                    }
                    OPACITY => {
                        profile.opacity = opacity(value);
                        if profile.opacity.is_none() {
                            ignored(OPACITY);
                        }
                    }
                    PROGRAM => program = Some(value),
                    PROGRAM_ARGS => words = args::parse(value).ok(),
                    _ => {
                        ignored("unknown keys");
                        extra.push(column.to_owned());
                    }
                }
            }
            // An older Xiu may have changed the session beside a program it does not know. What does
            // not fit together is left out as a whole, and the usual shell starts.
            match (program, words) {
                (Some(program), Some(words))
                    if program::valid(program) && profile.url == "shell://" =>
                {
                    profile.program = program.into();
                    profile.args = words;
                }
                (None, Some(words)) if words.is_empty() => {}
                _ => ignored(PROGRAM),
            }
            if !extra.is_empty() {
                profiles.extras.push((profile.name.clone(), extra));
            }
            profiles.entries.push(profile);
        }
        profiles.validate().ok()?;
        Some(profiles)
    }
}

// The limit counts Unicode characters of the collection as a JSON string, with its
// quotes and backslashes: a collection can be kept as such a string.
fn fits_pair(value: &str) -> bool {
    value.len() <= 4 * 4096
        && 2 + value
            .chars()
            .map(|c| match c {
                '"' | '\\' | '\n' | '\t' => 2,
                _ => 1,
            })
            .sum::<usize>()
            <= 4096
}

#[cfg(test)]
mod tests;
