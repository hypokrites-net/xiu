//! Bounded desktop settings decoders. A missing key differs from an explicit
//! request for the normal palette or for animations.
pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub high_contrast: Option<bool>,
    pub reduced_motion: Option<bool>,
}

fn contrast(name: &str) -> Option<bool> {
    (!name.is_empty())
        .then(|| name.ends_with("HighContrast") || name.ends_with("HighContrastInverse"))
}

struct Property<'a> {
    rest: &'a [u8],
    little: bool,
}

impl<'a> Property<'a> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.rest.split_off(..N)?.try_into().ok()
    }

    fn word(&mut self) -> Option<u32> {
        let bytes = self.take()?;
        Some(if self.little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn text(&mut self, len: usize) -> Option<&'a str> {
        let padded = len.checked_next_multiple_of(4)?;
        let bytes = self.rest.split_off(..padded)?.get(..len)?;
        let text = std::str::from_utf8(bytes).ok()?;
        (!text.contains('\0')).then_some(text)
    }
}

/// Decode the whole property on each notification. Serials (including each
/// setting's last-change serial) can wrap or restart with a new manager.
pub fn xsettings(bytes: &[u8]) -> Option<Settings> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let mut data = Property {
        little: match bytes.first()? {
            0 => true,
            1 => false,
            _ => return None,
        },
        rest: bytes.get(4..)?,
    };
    let _serial = data.word()?;
    let count = data.word()?;
    let mut settings = Settings::default();
    for _ in 0..count {
        let [kind, _, a, b] = data.take()?;
        let len = if data.little {
            u16::from_le_bytes([a, b])
        } else {
            u16::from_be_bytes([a, b])
        };
        let name = data.text(len.into())?;
        let _changed = data.word()?;
        match kind {
            0 => {
                let value = data.word()?;
                if name == "Gtk/EnableAnimations" {
                    settings.reduced_motion = match value {
                        0 => Some(true),
                        1 => Some(false),
                        _ => None,
                    };
                }
            }
            1 => {
                let len = data.word()?;
                let value = data.text(len as usize)?;
                if name == "Net/ThemeName" {
                    settings.high_contrast = contrast(value);
                }
            }
            2 => {
                data.take::<8>()?;
            } // four CARD16 colour channels
            _ => return None,
        }
    }
    data.rest.is_empty().then_some(settings)
}

fn entries(bytes: &[u8], section: &str, mut visit: impl FnMut(&str, &str)) {
    if bytes.len() > MAX_BYTES || bytes.contains(&0) {
        return;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return;
    };
    let mut active = false;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == section;
        } else if active && let Some((key, value)) = line.split_once('=') {
            visit(key.trim(), value.trim());
        }
    }
}

pub fn gtk(bytes: &[u8]) -> Settings {
    let mut settings = Settings::default();
    entries(bytes, "[Settings]", |key, value| match key {
        "gtk-theme-name" => settings.high_contrast = contrast(value),
        "gtk-enable-animations" => {
            settings.reduced_motion = if value == "0" || value.eq_ignore_ascii_case("false") {
                Some(true)
            } else if value == "1" || value.eq_ignore_ascii_case("true") {
                Some(false)
            } else {
                None
            };
        }
        _ => {}
    });
    settings
}

pub fn kde_reduced_motion(bytes: &[u8]) -> Option<bool> {
    let mut reduced = None;
    entries(bytes, "[KDE]", |key, value| {
        if key == "AnimationDurationFactor" {
            reduced = value
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.)
                .map(|v| v == 0.);
        }
    });
    reduced
}

#[cfg(test)]
mod tests;
