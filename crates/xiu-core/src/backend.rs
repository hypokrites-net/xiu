//! The renderers Xiu tries, in order: Vulkan first, OpenGL when no Vulkan adapter or surface works.
//! DirectX and Metal are not renderers Xiu knows: there is no value for them here, and they are not
//! compiled into wgpu (xiu-render's Cargo.toml).

use std::fmt;

/// A renderer Xiu can draw with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderBackend {
    Vulkan,
    /// OpenGL (wgpu's GLES backend: WGL on Windows, EGL on Linux).
    Gl,
}

impl RenderBackend {
    /// The name shown in the title and the log.
    pub fn name(self) -> &'static str {
        match self {
            RenderBackend::Vulkan => "Vulkan",
            RenderBackend::Gl => "OpenGL",
        }
    }
}

impl fmt::Display for RenderBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The environment variable that narrows the order to one renderer for a check
/// (`vulkan` or `gl`); unset, both are tried, Vulkan first.
pub const BACKEND_ENV: &str = "LIMINAL_XIU_BACKEND";

/// The order Xiu tries renderers in, from the value of [`BACKEND_ENV`] (if set).
/// An unknown value is ignored (a warning is logged) and the default order is used.
pub fn attempt_order(choice: Option<&str>) -> Vec<RenderBackend> {
    let default = vec![RenderBackend::Vulkan, RenderBackend::Gl];
    match choice.map(|c| c.trim().to_ascii_lowercase()) {
        None => default,
        Some(c) if c.is_empty() => default,
        Some(c) if c == "vulkan" => vec![RenderBackend::Vulkan],
        Some(c) if c == "gl" || c == "opengl" || c == "gles" => vec![RenderBackend::Gl],
        Some(other) => {
            log::warn!("{BACKEND_ENV}={other:?} is not vulkan or gl: trying Vulkan, then OpenGL");
            default
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vulkan_is_tried_before_opengl() {
        assert_eq!(
            attempt_order(None),
            vec![RenderBackend::Vulkan, RenderBackend::Gl]
        );
        assert_eq!(
            attempt_order(Some("")),
            vec![RenderBackend::Vulkan, RenderBackend::Gl]
        );
    }

    #[test]
    fn a_check_can_narrow_the_order_to_one_renderer() {
        assert_eq!(attempt_order(Some("gl")), vec![RenderBackend::Gl]);
        assert_eq!(attempt_order(Some(" OpenGL ")), vec![RenderBackend::Gl]);
        assert_eq!(attempt_order(Some("vulkan")), vec![RenderBackend::Vulkan]);
    }

    #[test]
    fn directx_or_metal_asked_for_still_gives_vulkan_then_opengl() {
        for asked in ["dx12", "directx", "metal", "webgpu"] {
            assert_eq!(
                attempt_order(Some(asked)),
                vec![RenderBackend::Vulkan, RenderBackend::Gl],
                "{asked}"
            );
        }
    }

    #[test]
    fn the_names_shown_are_the_two_renderers() {
        assert_eq!(RenderBackend::Vulkan.to_string(), "Vulkan");
        assert_eq!(RenderBackend::Gl.to_string(), "OpenGL");
    }
}
