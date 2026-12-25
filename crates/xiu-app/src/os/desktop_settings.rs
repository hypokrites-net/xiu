//! Linux desktop settings. Only the monitor touches files and the X server.

use super::VisualPreferences;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use xiu_core::linux::settings::{Settings, gtk, kde_reduced_motion};

#[cfg(target_os = "linux")]
mod monitor;
#[cfg(target_os = "linux")]
pub(crate) use monitor::Monitor;

fn focus_due(last: &mut Instant, now: Instant) -> bool {
    if now.duration_since(*last) < Duration::from_secs(5) {
        return false;
    }
    *last = now;
    true
}

// Per key: XSETTINGS first, then GTK 4 before GTK 3 in each directory,
// starting at XDG_CONFIG_HOME (else HOME/.config), then XDG_CONFIG_DIRS
// in order. The first KDE factor in that directory order independently
// disables motion if zero. Otherwise absent keys mean normal colours/motion.
fn resolve(
    mut settings: Settings,
    env: impl Fn(&str) -> Option<OsString>,
    mut read: impl FnMut(&Path) -> Option<Vec<u8>>,
) -> VisualPreferences {
    let absolute = |name| env(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let user = absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|p| p.join(".config")));
    let system = env("XDG_CONFIG_DIRS")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            Path::new(std::path::MAIN_SEPARATOR_STR)
                .join("etc")
                .join("xdg")
                .into_os_string()
        });
    let dirs = std::env::split_paths(&system)
        .take(32)
        .filter(|p| p.is_absolute());
    let mut kde = None;
    for dir in user.into_iter().chain(dirs) {
        for version in ["gtk-4.0", "gtk-3.0"] {
            if settings.high_contrast.is_some() && settings.reduced_motion.is_some() {
                break;
            }
            if let Some(bytes) = read(&dir.join(version).join("settings.ini")) {
                let file = gtk(&bytes);
                settings.high_contrast = settings.high_contrast.or(file.high_contrast);
                settings.reduced_motion = settings.reduced_motion.or(file.reduced_motion);
            }
        }
        if kde.is_none() && settings.reduced_motion != Some(true) {
            kde = read(&dir.join("kdeglobals")).and_then(|bytes| kde_reduced_motion(&bytes));
        }
    }
    VisualPreferences {
        high_contrast: settings.high_contrast.unwrap_or_default(),
        reduced_motion: settings.reduced_motion.unwrap_or_default() || kde.unwrap_or_default(),
        // no setting that the desktops share
        effects_off: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_refreshes_are_throttled_without_postponing_the_next_one() {
        let start = Instant::now();
        let mut last = start;
        for seconds in 0..=10 {
            assert_eq!(
                focus_due(&mut last, start + Duration::from_secs(seconds)),
                matches!(seconds, 5 | 10)
            );
        }
    }

    #[test]
    fn manager_wins_per_key_then_user_gtk4_gtk3_then_system_directories() {
        let root = std::env::current_dir().unwrap();
        let user = root.join("user");
        let home = root.join("home");
        let first = root.join("first");
        let second = root.join("second");
        let env = |name: &str| match name {
            "XDG_CONFIG_HOME" => Some(user.clone().into_os_string()),
            "HOME" => Some(home.clone().into_os_string()),
            "XDG_CONFIG_DIRS" => Some(std::env::join_paths([&first, &second]).unwrap()),
            _ => None,
        };
        let read = |path: &Path| {
            let data = if path == user.join("gtk-4.0/settings.ini") {
                "[Settings]\ngtk-theme-name=HighContrast"
            } else if path == user.join("gtk-3.0/settings.ini") {
                "[Settings]\ngtk-theme-name=Light\ngtk-enable-animations=false"
            } else if path == home.join(".config/gtk-4.0/settings.ini") {
                "[Settings]\ngtk-theme-name=Light"
            } else if path == first.join("gtk-4.0/settings.ini") {
                "[Settings]\ngtk-theme-name=HighContrast\ngtk-enable-animations=true"
            } else if path == second.join("gtk-4.0/settings.ini") {
                "[Settings]\ngtk-enable-animations=false"
            } else {
                return None;
            };
            Some(data.as_bytes().to_vec())
        };
        let both = VisualPreferences {
            high_contrast: true,
            reduced_motion: true,
            ..Default::default()
        };
        assert_eq!(resolve(Settings::default(), env, read), both);
        for high_contrast in [None, Some(false)] {
            for reduced_motion in [None, Some(false)] {
                let manager = Settings {
                    high_contrast,
                    reduced_motion,
                };
                assert_eq!(
                    resolve(manager, env, read),
                    VisualPreferences {
                        high_contrast: high_contrast.is_none(),
                        reduced_motion: reduced_motion.is_none(),
                        ..Default::default()
                    }
                );
            }
        }
        let no_config = |k: &str| {
            if k == "XDG_CONFIG_HOME" {
                Some("relative".into())
            } else {
                env(k)
            }
        };
        assert_eq!(
            resolve(Settings::default(), no_config, read),
            VisualPreferences::default()
        );
        let system_only = |k: &str| if k == "XDG_CONFIG_DIRS" { env(k) } else { None };
        assert_eq!(
            resolve(Settings::default(), system_only, read),
            VisualPreferences {
                high_contrast: true,
                ..Default::default()
            }
        );
        assert_eq!(
            resolve(Settings::default(), |_| None, |_| None),
            VisualPreferences::default()
        );
    }

    #[test]
    fn kde_zero_disables_motion_and_a_user_factor_shadows_system_kde() {
        let root = std::env::current_dir().unwrap();
        let env = |k: &str| match k {
            "HOME" => Some(root.clone().into_os_string()),
            "XDG_CONFIG_DIRS" => Some(root.join("system").into_os_string()),
            _ => None,
        };
        for user_factor in [None, Some(1)] {
            let read = |p: &Path| {
                let factor = if p == root.join(".config/kdeglobals") {
                    user_factor?
                } else if p == root.join("system/kdeglobals") {
                    0
                } else {
                    return None;
                };
                Some(format!("[KDE]\nAnimationDurationFactor={factor}").into_bytes())
            };
            let manager = Settings {
                reduced_motion: Some(false),
                high_contrast: None,
            };
            assert_eq!(
                resolve(manager, env, read).reduced_motion,
                user_factor.is_none()
            );
        }
    }
}
