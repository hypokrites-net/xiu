//! The window's title: "Liminal 修", and once a renderer runs, which one and on what adapter ("Liminal 修 · Vulkan ·
//! NVIDIA GeForce RTX 5090"); in the shell the `backend` command names the renderer (shell.rs; its banner is the same
//! everywhere). And the words shown when no renderer can draw.

use crate::RenderBackend;

/// The app's name as its window shows it (UTF-8).
pub const APP_TITLE: &str = "Liminal 修";

/// What separates the parts of the title.
pub const SEPARATOR: &str = " · ";

/// The window title, with the renderer and adapter once they are known.
pub fn window_title(running: Option<(RenderBackend, &str)>) -> String {
    match running {
        None => APP_TITLE.to_string(),
        Some((backend, adapter)) => {
            let adapter = adapter.trim();
            if adapter.is_empty() {
                format!("{APP_TITLE}{SEPARATOR}{backend}")
            } else {
                format!("{APP_TITLE}{SEPARATOR}{backend}{SEPARATOR}{adapter}")
            }
        }
    }
}

/// A native tab's program title, falling back to the profile before the program supplies one.
pub fn tab_window_title(title: Option<&str>, profile: &str) -> String {
    let name = title
        .map(clean_title)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| profile.to_string());

    let clipped: String = name.chars().take(256).collect();
    format!("{APP_TITLE}{SEPARATOR}{clipped}")
}

fn clean_title(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            !matches!(
                c,
                '\x1b' | '\x07' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
        })
        .collect()
}

/// The words shown when no renderer could draw (Vulkan and OpenGL): what was tried and why each
/// failed.
pub fn no_renderer_message(failures: &[(RenderBackend, String)]) -> String {
    let which = match failures {
        [(only, _)] => format!("{only} (the only renderer asked for) could not"),
        [(a, _), (b, _)] => format!("neither {a} nor {b} could"),
        _ => "no renderer could".to_string(),
    };
    let mut text = format!("{APP_TITLE} cannot start: {which} draw its window on this computer.");
    for (backend, why) in failures {
        text.push_str(&format!("\n\n{backend}: {why}"));
    }
    text.push_str("\n\nUpdating the graphics driver may help.");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_cleans_hostile_titles() {
        assert_eq!(
            tab_window_title(Some("hello\x1b\x07world"), "zsh"),
            "Liminal 修 · helloworld"
        );
        assert_eq!(
            tab_window_title(Some("\u{202E}reversed"), "zsh"),
            "Liminal 修 · reversed"
        );
        assert_eq!(
            tab_window_title(Some("\x1b\x07\u{202E}"), "zsh"),
            "Liminal 修 · zsh"
        );
    }

    #[test]
    fn a_tab_clips_long_titles() {
        let long = "a".repeat(300);
        let result = tab_window_title(Some(&long), "zsh");
        assert_eq!(result.len(), APP_TITLE.len() + SEPARATOR.len() + 256);
        assert!(result.ends_with(&"a".repeat(256)));
    }

    #[test]
    fn a_tab_uses_the_program_title_or_the_profile() {
        for title in [None, Some("")] {
            assert_eq!(tab_window_title(title, "zsh"), "Liminal 修 · zsh");
        }
        assert_eq!(
            tab_window_title(Some("editor"), "zsh"),
            "Liminal 修 · editor"
        );
    }

    #[test]
    fn the_title_is_liminal_xiu_in_utf8() {
        assert_eq!(window_title(None), "Liminal 修");
        assert_eq!(
            "修".as_bytes(),
            [0xE4, 0xBF, 0xAE],
            "修 is U+4FEE, three bytes in UTF-8"
        );
        assert!(window_title(None).ends_with('\u{4FEE}'));
    }

    #[test]
    fn the_title_names_the_renderer_and_the_adapter() {
        assert_eq!(
            window_title(Some((RenderBackend::Vulkan, "NVIDIA GeForce RTX 5090"))),
            "Liminal 修 · Vulkan · NVIDIA GeForce RTX 5090"
        );
        assert_eq!(
            window_title(Some((RenderBackend::Gl, " Intel(R) UHD Graphics "))),
            "Liminal 修 · OpenGL · Intel(R) UHD Graphics"
        );
        assert_eq!(
            window_title(Some((RenderBackend::Gl, ""))),
            "Liminal 修 · OpenGL"
        );
    }

    #[test]
    fn the_message_without_a_renderer_says_what_was_tried() {
        let text = no_renderer_message(&[
            (RenderBackend::Vulkan, "no adapter".into()),
            (RenderBackend::Gl, "no surface".into()),
        ]);
        assert!(text.starts_with("Liminal 修 cannot start"));
        assert!(text.contains("Vulkan: no adapter"));
        assert!(text.contains("OpenGL: no surface"));
        assert!(text.contains("neither Vulkan nor OpenGL could draw its window on this computer"));
        assert!(!text.contains("DirectX") && !text.contains("DX12"));
        // with one renderer asked for (LIMINAL_XIU_BACKEND), the words name that one only
        let one = no_renderer_message(&[(RenderBackend::Vulkan, "no surface".into())]);
        assert!(
            one.contains("Vulkan (the only renderer asked for) could not draw"),
            "{one}"
        );
        assert!(!one.contains("OpenGL"), "{one}");
    }
}
