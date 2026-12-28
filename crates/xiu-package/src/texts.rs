//! Licence texts that no package of a crate brings along: of crates that leave theirs out, and of Rust's standard
//! library, which is in every program. Each file in `texts/` is a whole copy, `texts/README.md` says from where.

/// A text for a crate whose package has none.
pub struct Kept {
    pub name: &'static str,
    /// Another version is looked at anew.
    pub version: &'static str,
    /// The side of the crate's licence that the text is of.
    pub taken: &'static str,
    pub text: &'static str,
}

const APACHE: &str = include_str!("../texts/Apache-2.0.txt");

pub const KEPT: [Kept; 4] = [
    Kept {
        name: "alloc-stdlib",
        version: "0.2.4",
        taken: "BSD-3-Clause",
        text: include_str!("../texts/crates/alloc-stdlib"),
    },
    Kept {
        name: "clipboard-win",
        version: "5.4.3",
        taken: "BSL-1.0",
        text: include_str!("../texts/crates/clipboard-win"),
    },
    Kept {
        name: "profiling",
        version: "1.0.18",
        taken: "Apache-2.0",
        text: APACHE,
    },
    Kept {
        name: "spirv",
        version: "0.4.0+sdk-1.4.341.0",
        taken: "Apache-2.0",
        text: APACHE,
    },
];

/// Something in a package that others made, with a notice of its own.
pub struct Also {
    pub name: &'static str,
    pub version: &'static str,
    /// The texts in the package. Of a file `.xml` it is what stands in its element `copyright`.
    pub files: &'static [&'static str],
    pub what: &'static str,
}

const PROTOCOLS: &str = "Its code is generated from descriptions of Wayland protocols, which have a notice of their own.";

pub const ALSO: [Also; 4] = [
    Also {
        name: "wayland-client",
        version: "0.31.15",
        files: &["wayland.xml"],
        what: PROTOCOLS,
    },
    Also {
        name: "wayland-protocols",
        version: "0.32.13",
        files: &["protocols/COPYING"],
        what: PROTOCOLS,
    },
    Also {
        name: "wayland-protocols-plasma",
        version: "0.3.12",
        files: &[
            "plasma-wayland-protocols/LICENSES/LGPL-2.1-or-later.txt",
            "plasma-wayland-protocols/src/protocols/blur.xml",
        ],
        what: "The crate is under MIT. Its code is generated from KDE's descriptions of Wayland protocols, and 17 of \
               these files say LGPL-2.1-or-later. The window library uses one of them, `blur.xml`.",
    },
    Also {
        name: "wayland-protocols-wlr",
        version: "0.3.12",
        files: &[
            "wlr-protocols/unstable/wlr-data-control-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-export-dmabuf-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-foreign-toplevel-management-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-gamma-control-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-input-inhibitor-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-layer-shell-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-output-management-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-output-power-management-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-screencopy-unstable-v1.xml",
            "wlr-protocols/unstable/wlr-virtual-pointer-unstable-v1.xml",
        ],
        what: PROTOCOLS,
    },
];

/// What others made in Xiu's own crates. Its text is in the crate.
pub struct Part {
    pub name: &'static str,
    pub what: &'static str,
    pub licence: &'static str,
}

pub const PARTS: [Part; 4] = [
    Part {
        name: "lhtml-css",
        what: "the default style sheets, from the WHATWG's HTML Standard",
        licence: "BSD-3-Clause",
    },
    Part {
        name: "lhtml-layout",
        what: "the hyphenation patterns of TeX for American English",
        licence: "their own, a free one",
    },
    Part {
        name: "lhtml-parse",
        what: "the names of characters and the list of old document types, from the WHATWG's HTML Standard",
        licence: "BSD-3-Clause",
    },
    Part {
        name: "xiu-app",
        what: "icons of the folders, from Microsoft's Fluent UI System Icons",
        licence: "MIT",
    },
];

/// The release of Rust that the texts of [`RUST`] are from, and its commit, which stands in every program built with it.
pub const RUST_VERSION: &str = "1.100.1";
pub const RUST_COMMIT: &str = "20ddd01716a87c0fcf06ae4752d85a4abc15bcdf";

/// A part of Rust's standard library.
pub struct Library {
    pub name: &'static str,
    pub version: &'static str,
    pub licence: &'static str,
    pub taken: &'static str,
    pub linux_only: bool,
    pub texts: &'static [&'static str],
}

const fn library(
    name: &'static str,
    version: &'static str,
    licence: &'static str,
    linux_only: bool,
    texts: &'static [&'static str],
) -> Library {
    Library {
        name,
        version,
        licence,
        taken: "MIT",
        linux_only,
        texts,
    }
}

const EITHER: &str = "MIT OR Apache-2.0";

pub const RUST: [Library; 12] = [
    Library {
        taken: "MIT AND Unicode-3.0",
        ..library(
            "std",
            RUST_VERSION,
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            false,
            &[
                include_str!("../texts/rust/std"),
                include_str!("../texts/rust/stdarch"),
                include_str!("../texts/rust/portable-simd"),
                include_str!("../texts/rust/backtrace"),
                include_str!("../texts/rust/Unicode-3.0.txt"),
            ],
        )
    },
    Library {
        taken: "MIT AND Apache-2.0 WITH LLVM-exception",
        ..library(
            "compiler_builtins",
            "0.1.160",
            "MIT AND Apache-2.0 WITH LLVM-exception",
            false,
            &[
                include_str!("../texts/rust/compiler-builtins"),
                include_str!("../texts/rust/libm"),
            ],
        )
    },
    library(
        "cfg-if",
        "1.0.4",
        EITHER,
        false,
        &[include_str!("../texts/rust/cfg-if")],
    ),
    library(
        "hashbrown",
        "0.17.1",
        EITHER,
        false,
        &[include_str!("../texts/rust/hashbrown")],
    ),
    library(
        "rustc-demangle",
        "0.1.28",
        EITHER,
        false,
        &[include_str!("../texts/rust/rustc-demangle")],
    ),
    library(
        "addr2line",
        "0.27.1",
        EITHER,
        true,
        &[include_str!("../texts/rust/addr2line")],
    ),
    library(
        "adler2",
        "2.0.1",
        "0BSD OR MIT OR Apache-2.0",
        true,
        &[include_str!("../texts/rust/adler2")],
    ),
    library(
        "gimli",
        "0.34.0",
        EITHER,
        true,
        &[include_str!("../texts/rust/gimli")],
    ),
    library(
        "libc",
        "0.2.189",
        EITHER,
        true,
        &[include_str!("../texts/rust/libc")],
    ),
    library(
        "memchr",
        "2.8.3",
        "Unlicense OR MIT",
        true,
        &[include_str!("../texts/rust/memchr")],
    ),
    library(
        "miniz_oxide",
        "0.9.1",
        "MIT OR Zlib OR Apache-2.0",
        true,
        &[include_str!("../texts/rust/miniz_oxide")],
    ),
    library(
        "object",
        "0.39.1",
        EITHER,
        true,
        &[include_str!("../texts/rust/object")],
    ),
];
