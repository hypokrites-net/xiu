# Licence texts

`xiu-package` puts these texts into the notices, because no package of a crate brings them along. Each file is a whole
copy.

| File | For | Copied from |
| --- | --- | --- |
| `Apache-2.0.txt` | `profiling` 1.0.18, `spirv` 0.4.0+sdk-1.4.341.0 | the installation of Rust, `share/doc/rust/licenses` |
| `crates/alloc-stdlib` | `alloc-stdlib` 0.2.4 | the package of `alloc-no-stdlib` 2.0.4, a crate of the same repository |
| `crates/clipboard-win` | `clipboard-win` 5.4.3 | the package of `error-code` 3.4.0, by the same author: the Boost licence, which names nobody |
| `rust/std` | Rust's standard library, 1.100.1 | `share/doc/rust/COPYRIGHT-library.html`, the part on Rust's own files, without the HTML |
| `rust/Unicode-3.0.txt` | the same | `share/doc/rust/licenses` |
| `rust/stdarch`, `portable-simd`, `backtrace`, `compiler-builtins`, `libm` | the same | the folders of these names in Rust's sources, `library` (the component `rust-src`) |
| the others in `rust` | the crates in Rust's standard library | `library/vendor` of Rust's sources, the file `LICENSE-MIT` |

`harfrust` 0.5.2 (MIT) is the one crate whose text is still missing. Its package has none, and it names the people who
hold the copyright, so no general text can stand for it. It is the file `LICENSE` of
<https://github.com/harfbuzz/harfrust>.

To add a text, copy the file here, whole, and name it in `src/texts.rs`. Do the same again when the version of a crate
in this list changes.

For another release of Rust copy the files of `rust` anew, from its installation and the component `rust-src`. The
versions of the crates in its standard library are in `library/Cargo.lock`. Then change `RUST`, `RUST_VERSION` and
`RUST_COMMIT` (`rustc -vV` prints it) in `src/texts.rs`.
