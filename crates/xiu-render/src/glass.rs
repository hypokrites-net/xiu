//! The ground of the window let through to what is behind it: how strong the ground is, and how a
//! window's surface is composed with the desktop where it can be.
//!
//! Only the ground is weaker. Letters, the cursor, a selection, cells with a colour of their own
//! and everything Xiu lays on the text (menus, panels, questions, the row of tabs) are drawn as
//! in a solid window. The frame holds premultiplied colour: its ground is black at the chosen
//! strength, and each thing drawn on it adds its own alpha.

use xiu_core::RenderBackend;

/// The weakest ground there is, in percent.
pub const LEAST: u8 = 30;
/// A solid window, in percent.
pub const SOLID: u8 = 100;

/// A see-through ground as the painter draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glass {
    /// How much of the ground there is, of 255.
    strength: u8,
    /// Cells to which a program gave a colour of its own are let through too.
    pub cells: bool,
    /// The ground is stronger under letters that could not be read otherwise.
    pub readable: bool,
}

impl Glass {
    /// A ground that is all there, on a surface that is composed by its alpha whatever is
    /// asked: every pixel is given its full alpha, also behind a scheme that left it open.
    pub const FULL: Glass = Glass {
        strength: 255,
        cells: false,
        readable: false,
    };

    /// The ground at `percent` (from [`LEAST`] on); none at 100 and more, where the window is
    /// solid and nothing is done for it.
    pub fn new(percent: u8, cells: bool, readable: bool) -> Option<Glass> {
        (percent < SOLID).then(|| Glass {
            strength: ((u32::from(percent.max(LEAST)) * 255 + 50) / 100) as u8,
            cells,
            readable,
        })
    }

    /// How much of the ground there is, of 255.
    pub fn strength(self) -> u8 {
        self.strength
    }

    /// The ground's share, 0 to 1.
    pub(crate) fn share(self) -> f64 {
        f64::from(self.strength) / 255.
    }

    /// Whether anything is let through at all.
    pub(crate) fn open(self) -> bool {
        self.strength < 255
    }
}

/// Where the window is, as far as it decides how its surface is composed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Windows,
    Wayland,
    /// `alpha`: the window was made with a visual that has alpha (it cannot get one later);
    /// `composited`: a compositing manager runs.
    X11 {
        alpha: bool,
        composited: bool,
    },
    Other,
}

impl Host {
    /// Whether the system composes this window by its alpha even while it is meant to be solid.
    pub fn always_by_alpha(self) -> bool {
        matches!(self, Host::X11 { alpha: true, .. })
    }
}

/// How a surface is composed with what is behind the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Composed {
    /// The surface offers this mode by name.
    Named(wgpu::CompositeAlphaMode),
    /// The surface names no such mode, but its pixels carry their alpha to the system, which
    /// composes a window that asks for it by that alpha.
    ByItsAlpha,
}

/// Why a window stays solid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Solid {
    /// The surface offers no mode in which its alpha is used.
    NoMode,
    /// Nothing composes the windows of this X server.
    NoCompositor,
    /// The window was made without alpha, which an X window cannot get later.
    NewWindow,
}

/// What a surface that offers `offered` gives for a see-through ground. The frame is
/// premultiplied, so that mode is taken wherever it is offered. Vulkan on an X window with alpha
/// may name only "as the system has it": an X server composes such a window by its alpha, colour
/// premultiplied. For OpenGL one mode is named, opaque, on every system: the pixels still carry
/// their alpha, and the system uses it once the window asks for that.
pub fn compose(
    offered: &[wgpu::CompositeAlphaMode],
    backend: RenderBackend,
    host: Host,
) -> Result<Composed, Solid> {
    use wgpu::CompositeAlphaMode as Mode;
    if let Host::X11 { alpha, composited } = host {
        if !composited {
            return Err(Solid::NoCompositor);
        }
        if !alpha {
            return Err(Solid::NewWindow);
        }
    }
    if offered.contains(&Mode::PreMultiplied) {
        return Ok(Composed::Named(Mode::PreMultiplied));
    }
    match (host, backend) {
        (Host::X11 { .. }, RenderBackend::Vulkan) if offered.contains(&Mode::Inherit) => {
            Ok(Composed::Named(Mode::Inherit))
        }
        (Host::Windows | Host::Wayland | Host::X11 { .. }, RenderBackend::Gl) => {
            Ok(Composed::ByItsAlpha)
        }
        _ => Err(Solid::NoMode),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::CompositeAlphaMode::{Inherit, Opaque, PostMultiplied, PreMultiplied};
    use xiu_core::RenderBackend::{Gl, Vulkan};

    const X11: Host = Host::X11 {
        alpha: true,
        composited: true,
    };

    #[test]
    fn the_strength_is_the_percent_within_its_limits_and_none_when_solid() {
        let strength = |percent| Glass::new(percent, false, true).map(Glass::strength);
        assert_eq!(strength(100), None);
        assert_eq!(strength(255), None);
        assert_eq!(strength(99), Some(252));
        assert_eq!(strength(85), Some(217));
        assert_eq!(strength(50), Some(128));
        assert_eq!(strength(30), Some(77));
        // nothing weaker than the least
        assert_eq!(strength(0), strength(LEAST));
        assert!(Glass::new(50, false, true).unwrap().open());
        assert!(!Glass::FULL.open());
        assert_eq!(Glass::FULL.share(), 1.0);
    }

    #[test]
    fn each_surface_is_composed_by_the_mode_it_offers() {
        for (offered, backend, host, expected) in [
            // Vulkan names its modes: premultiplied wherever it is there
            (
                &[Opaque, PreMultiplied][..],
                Vulkan,
                Host::Wayland,
                Ok(Composed::Named(PreMultiplied)),
            ),
            (
                &[Opaque, PreMultiplied, PostMultiplied],
                Vulkan,
                Host::Windows,
                Ok(Composed::Named(PreMultiplied)),
            ),
            (
                &[Inherit, PreMultiplied],
                Vulkan,
                X11,
                Ok(Composed::Named(PreMultiplied)),
            ),
            // an X window with alpha is composed by it
            (&[Inherit], Vulkan, X11, Ok(Composed::Named(Inherit))),
            // a driver that offers opaque alone, or what is not premultiplied: solid
            (&[Opaque], Vulkan, Host::Windows, Err(Solid::NoMode)),
            (
                &[Opaque, Inherit],
                Vulkan,
                Host::Windows,
                Err(Solid::NoMode),
            ),
            (
                &[Opaque, PostMultiplied],
                Vulkan,
                Host::Wayland,
                Err(Solid::NoMode),
            ),
            (&[Opaque], Vulkan, X11, Err(Solid::NoMode)),
            // OpenGL names opaque alone everywhere, and its pixels carry their alpha
            (&[Opaque], Gl, Host::Windows, Ok(Composed::ByItsAlpha)),
            (&[Opaque], Gl, Host::Wayland, Ok(Composed::ByItsAlpha)),
            (&[Opaque], Gl, X11, Ok(Composed::ByItsAlpha)),
            // a system that is not known to compose a window by its alpha
            (&[Opaque], Gl, Host::Other, Err(Solid::NoMode)),
            (&[], Vulkan, Host::Other, Err(Solid::NoMode)),
        ] {
            assert_eq!(
                compose(offered, backend, host),
                expected,
                "{offered:?} {backend} {host:?}"
            );
        }
    }

    #[test]
    fn an_x_window_needs_a_compositor_and_alpha_from_its_start() {
        let all = [Opaque, Inherit, PreMultiplied];
        for backend in [Vulkan, Gl] {
            let alone = Host::X11 {
                alpha: true,
                composited: false,
            };
            assert_eq!(compose(&all, backend, alone), Err(Solid::NoCompositor));
            let plain = Host::X11 {
                alpha: false,
                composited: true,
            };
            assert_eq!(compose(&all, backend, plain), Err(Solid::NewWindow));
            assert!(compose(&all, backend, X11).is_ok());
        }
        // such a window is composed by its alpha while it is solid too
        assert!(X11.always_by_alpha());
        for host in [
            Host::Windows,
            Host::Wayland,
            Host::Other,
            Host::X11 {
                alpha: false,
                composited: true,
            },
        ] {
            assert!(!host.always_by_alpha(), "{host:?}");
        }
    }
}
