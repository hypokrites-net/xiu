//! The manifest: the build, the system and mode it is for, its pinned revisions, and every file with its size and
//! SHA-256. It is JSON in one form only: the same release gives the same bytes, and other bytes are refused.

use serde::{Deserialize, Serialize};

use crate::files::{Files, Kind, at, bad_name, clashes, join, sha256, walk};
use crate::notices::{Source, notices};
use crate::pins::{Pin, pins, workspace_version};
use crate::texts::{RUST_COMMIT, RUST_VERSION};
use crate::version::Version;
use crate::{Refused, Result, pe, product};

/// The manifest's and the notices' names in a flat folder: finished binaries side by side, and Windows' package.
pub const FLAT: Place = Place {
    manifest: "manifest.json",
    notices: "NOTICES.txt",
    programs: "",
};
/// Their names in the Linux tree below a prefix.
pub const TREE: Place = Place {
    manifest: "share/liminal-xiu/manifest.json",
    notices: "share/doc/liminal-xiu/NOTICES.txt",
    programs: "bin",
};

/// Where a package has its fixed files.
#[derive(Debug, PartialEq, Eq)]
pub struct Place {
    pub manifest: &'static str,
    pub notices: &'static str,
    pub programs: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum System {
    #[serde(rename = "linux-x86_64")]
    Linux,
    #[serde(rename = "windows-x86_64")]
    Windows,
}

impl System {
    pub const ALL: [Self; 2] = [Self::Linux, Self::Windows];

    pub fn name(self) -> &'static str {
        match self {
            Self::Linux => "linux-x86_64",
            Self::Windows => "windows-x86_64",
        }
    }
    /// Cargo's name of it.
    pub fn target(self) -> &'static str {
        match self {
            Self::Linux => "x86_64-unknown-linux-gnu",
            Self::Windows => "x86_64-pc-windows-msvc",
        }
    }
    /// The system this program was built for, if releases are made for it.
    pub fn here() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(Self::Linux),
            ("windows", "x86_64") => Some(Self::Windows),
            _ => None,
        }
    }
}

/// What a release is for. There is one kind, and every manifest names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The user's own window, Classic mode and the `xiu` command.
    Desktop,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
        }
    }
    /// The programs a release has, without `.exe`. On Windows this tool is one of them: the list of installed apps
    /// needs a program that uninstalls.
    pub fn programs(self, system: System) -> &'static [&'static str] {
        match (self, system) {
            (Self::Desktop, System::Linux) => &["liminal-xiu", "xiu"],
            (Self::Desktop, System::Windows) => product::PROGRAMS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// A program: it may be started where the system marks that.
    pub runs: bool,
}

impl Entry {
    pub fn of(path: &str, bytes: &[u8], runs: bool) -> Self {
        Self {
            path: path.into(),
            size: bytes.len() as u64,
            sha256: sha256(bytes),
            runs,
        }
    }
    pub fn fits(&self, bytes: &[u8]) -> bool {
        self.size == bytes.len() as u64 && self.sha256 == sha256(bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    format: u32,
    product: String,
    version: String,
    cargo_version: String,
    pub system: System,
    pub mode: Mode,
    pub pins: Vec<Pin>,
    pub files: Vec<Entry>,
}

impl Manifest {
    pub fn new(
        version: Version,
        system: System,
        mode: Mode,
        pins: Vec<Pin>,
        mut files: Vec<Entry>,
    ) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Self {
            format: 1,
            product: product::ID.into(),
            version: version.to_string(),
            cargo_version: version.cargo(),
            system,
            mode,
            pins,
            files,
        }
    }

    pub fn version(&self) -> Result<Version> {
        Version::parse(&self.version)
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut bytes = serde_json::to_vec_pretty(self).expect("plain data");
        bytes.push(b'\n');
        bytes
    }

    /// Reads a manifest that lies at `place`: the one form, a release's version, safe names, and the files no
    /// release is without.
    pub fn read(bytes: &[u8], place: &Place) -> Result<Self> {
        let found: Self =
            serde_json::from_slice(bytes).map_err(|e| Refused::one(format!("manifest: {e}")))?;
        let mut why = Vec::new();
        if found.format != 1 || found.product != product::ID {
            return Err(Refused::one(format!(
                "manifest: not one of {} in format 1",
                product::NAME
            )));
        }
        if found.version()?.cargo() != found.cargo_version {
            why.push(format!(
                "manifest: {} is not Cargo's {}",
                found.version, found.cargo_version
            ));
        }
        for entry in &found.files {
            let path = &entry.path;
            if let Some(bad) = bad_name(path) {
                why.push(format!("manifest: {path:?}: {bad}"));
            }
            if entry.sha256.len() != 64
                || !entry
                    .sha256
                    .bytes()
                    .all(|b| b"0123456789abcdef".contains(&b))
            {
                why.push(format!("manifest: {path:?}: not a SHA-256"));
            }
            if [FLAT.manifest, TREE.manifest]
                .iter()
                .any(|m| path.eq_ignore_ascii_case(m))
            {
                why.push(format!("manifest: {path:?}: it cannot name itself"));
            }
        }
        why.extend(
            clashes(found.files.iter().map(|f| f.path.as_str()))
                .iter()
                .map(|w| format!("manifest: {w}")),
        );
        if !found.files.is_sorted_by(|a, b| a.path < b.path) || found.bytes() != bytes {
            why.push("manifest: not in the form this tool writes".into());
        }
        let programs: Vec<String> = found.programs(place).collect();
        for path in programs.iter().map(String::as_str).chain([place.notices]) {
            if !found.files.iter().any(|f| f.path == path) {
                why.push(format!("manifest: {path} is missing from it"));
            }
        }
        for entry in &found.files {
            if entry.runs != programs.contains(&entry.path) {
                why.push(format!(
                    "manifest: {}: wrongly marked as a program or not",
                    entry.path
                ));
            }
        }
        Refused::unless_empty(why)?;
        Ok(found)
    }

    /// The names of the programs in a package.
    pub fn programs(&self, place: &Place) -> impl Iterator<Item = String> {
        let (system, folder) = (self.system, place.programs);
        self.mode
            .programs(self.system)
            .iter()
            .map(move |p| join(folder, &program_file(p, system)))
    }
}

pub fn program_file(program: &str, system: System) -> String {
    match system {
        System::Linux => program.into(),
        System::Windows => format!("{program}.exe"),
    }
}

/// The commit of the Rust that built a program: the paths of its standard library begin with `/rustc/COMMIT/`.
pub(crate) fn rust_commit(program: &[u8]) -> Option<&str> {
    const MARK: &[u8] = b"/rustc/";
    let paths = program.windows(MARK.len()).enumerate();
    paths.filter(|(_, w)| *w == MARK).find_map(|(at, _)| {
        let commit = program[at + MARK.len()..].split(|b| *b == b'/').next()?;
        let hex = commit.len() == 40 && commit.iter().all(u8::is_ascii_hexdigit);
        std::str::from_utf8(commit).ok().filter(|_| hex)
    })
}

/// Whether a file starts as a 64-bit x86 program of the system does (ELF, or PE).
pub(crate) fn is_program(bytes: &[u8], system: System) -> bool {
    match system {
        System::Linux => {
            bytes.starts_with(b"\x7fELF\x02\x01") && bytes.get(18..20) == Some(&[0x3e, 0])
        }
        System::Windows => {
            let header = bytes
                .get(0x3c..0x40)
                .and_then(|b| b.try_into().ok())
                .map(u32::from_le_bytes);
            let header = header.and_then(|i| bytes.get(i as usize..)).unwrap_or(&[]);
            bytes.starts_with(b"MZ") && header.starts_with(b"PE\0\0\x64\x86")
        }
    }
}

/// What a build says about itself: the texts of `Cargo.toml`, and what [`notices`] needs.
pub struct Build<'a> {
    pub version: Version,
    pub system: System,
    pub mode: Mode,
    pub cargo_toml: &'a str,
    pub source: Source<'a>,
}

/// Writes the notices and the manifest into a folder that has the finished programs and nothing else. What an
/// earlier run wrote is replaced.
pub fn make(folder: &mut dyn Files, build: &Build) -> Result<Manifest> {
    let Build {
        version,
        system,
        mode,
        ..
    } = *build;
    let mut why = Vec::new();
    let cargo = workspace_version(build.cargo_toml)?;
    if cargo != version.cargo() {
        let kind = if cargo.contains('-') {
            ", which is not a release"
        } else {
            ""
        };
        why.push(format!(
            "Cargo.toml is {cargo}{kind}: the build {version} needs {}",
            version.cargo()
        ));
    }
    let names: Vec<String> = mode
        .programs(system)
        .iter()
        .map(|p| program_file(p, system))
        .collect();
    let found = walk(folder, "")?;
    let mut entries = Vec::new();
    for name in &names {
        if !matches!(found.get(name), Some(Kind::File { .. })) {
            why.push(format!("{name}: missing"));
            continue;
        }
        let bytes = at(name, folder.read(name))?;
        if !is_program(&bytes, system) {
            why.push(format!("{name}: not a program for {}", system.name()));
        }
        if let Some(commit) = rust_commit(&bytes).filter(|c| *c != RUST_COMMIT) {
            why.push(format!(
                "{name}: built with another Rust ({commit}) than {RUST_VERSION}, whose notices this tool has"
            ));
        }
        if system == System::Windows {
            match pe::imports(&bytes) {
                None => why.push(format!("{name}: its import table cannot be read")),
                Some(found) => {
                    why.extend(found.iter().filter(|n| pe::redistributable(n)).map(|n| {
                        format!("{name}: it needs {n}; build with -C target-feature=+crt-static")
                    }))
                }
            }
        }
        entries.push(Entry::of(name, &bytes, true));
    }
    let written = [FLAT.notices, FLAT.manifest];
    for (name, kind) in &found {
        let ours = written.contains(&name.as_str()) && matches!(kind, Kind::File { .. });
        if !ours && !names.contains(name) {
            why.push(format!("{name}: not a file of a {} release", mode.name()));
        }
    }
    Refused::unless_empty(why)?;

    let text = notices(version, system, mode.programs(system), &build.source)?;
    entries.push(Entry::of(FLAT.notices, text.as_bytes(), false));
    let pins = pins(build.cargo_toml, build.source.locked)?;
    let manifest = Manifest::new(version, system, mode, pins, entries);
    let bytes = manifest.bytes();
    Manifest::read(&bytes, &FLAT)?;
    for (name, bytes) in written.iter().zip([text.as_bytes(), &bytes]) {
        if found.contains_key(*name) {
            at(name, folder.remove_file(name))?;
        }
        at(name, folder.create(name, bytes, false))?;
    }
    at("", folder.sync_folder(""))?;
    Ok(manifest)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fake::Fake;
    use crate::notices::tests::{sample, sample_lock, sample_texts};
    use crate::verify::verify;

    /// The smallest bytes that start as a program does.
    pub fn program(system: System, content: &str) -> Vec<u8> {
        let mut bytes = match system {
            System::Linux => b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x03\0\x3e\0".to_vec(),
            System::Windows => pe::tests::program(&["kernel32.dll"], &[]),
        };
        bytes.extend(content.as_bytes());
        bytes
    }

    pub fn binaries(system: System, mode: Mode, content: &str) -> Fake {
        let mut folder = Fake::default();
        for p in mode.programs(system) {
            folder
                .create(
                    &program_file(p, system),
                    &program(system, &format!("{p} {content}")),
                    true,
                )
                .unwrap();
        }
        folder
    }

    /// The flat folder of a Linux build with its manifest.
    pub fn made(version: &str) -> Fake {
        let mut folder = binaries(System::Linux, Mode::Desktop, version);
        run(&mut folder, version, Mode::Desktop).unwrap();
        folder
    }

    fn run(folder: &mut Fake, version: &str, mode: Mode) -> Result<Manifest> {
        run_with(folder, version, mode, "1.2.0")
    }

    fn run_with(folder: &mut Fake, version: &str, mode: Mode, cargo: &str) -> Result<Manifest> {
        let version = Version::parse(version)?;
        let mut data = sample();
        let mut locked = sample_lock();
        for i in [0, 1] {
            data["packages"][i]["version"] = serde_json::json!(version.cargo());
        }
        for l in locked.iter_mut().filter(|l| l.source.is_none()) {
            l.version = version.cargo();
        }
        make(
            folder,
            &Build {
                version,
                system: System::Linux,
                mode,
                cargo_toml: &format!("[workspace.package]\nversion = \"{cargo}\"\n"),
                source: Source {
                    metadata: &data.to_string(),
                    locked: &locked,
                    texts: &sample_texts,
                },
            },
        )
    }

    #[test]
    fn the_same_input_gives_the_same_bytes() {
        let mut first = made("1.2.0.7");
        let bytes = first.read("manifest.json").unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.starts_with(
            "{\n  \"format\": 1,\n  \"product\": \"liminal-xiu\",\n  \"version\": \"1.2.0.7\",\n  \
             \"cargo_version\": \"1.2.0\",\n  \"system\": \"linux-x86_64\",\n  \"mode\": \"desktop\",\n"
        ), "{text}");
        assert!(text.ends_with("}\n") && !text.contains('\r'));
        // again in the same folder, and in one whose files were made in another order
        run(&mut first, "1.2.0.7", Mode::Desktop).unwrap();
        assert_eq!(first.read("manifest.json").unwrap(), bytes);
        let mut second = Fake::default();
        for name in ["xiu", "liminal-xiu"] {
            second
                .create(name, &first.read(name).unwrap(), true)
                .unwrap();
        }
        run(&mut second, "1.2.0.7", Mode::Desktop).unwrap();
        assert_eq!(second.read("manifest.json").unwrap(), bytes);
        assert_eq!(
            second.read("NOTICES.txt").unwrap(),
            first.read("NOTICES.txt").unwrap()
        );
        verify(&second, "").unwrap();
    }

    #[test]
    fn the_folder_has_the_programs_of_a_release_and_nothing_else() {
        let why = |folder: &mut Fake, mode| run(folder, "1.2.0.7", mode).unwrap_err().to_string();
        let mut desktop = binaries(System::Linux, Mode::Desktop, "");
        let xiu = desktop.read("xiu").unwrap();
        desktop.remove_file("xiu").unwrap();
        assert!(why(&mut desktop, Mode::Desktop).contains("xiu: missing"));
        desktop.create("xiu", &xiu, true).unwrap();
        desktop.create("other", &xiu, true).unwrap();
        assert!(
            why(&mut desktop, Mode::Desktop).contains("other: not a file of a desktop release")
        );
        desktop.remove_file("other").unwrap();
        assert_eq!(
            run(&mut desktop, "1.2.0.7", Mode::Desktop)
                .unwrap()
                .files
                .len(),
            3
        );
        let mut desktop = binaries(System::Linux, Mode::Desktop, "");
        desktop.create("notes", b"", false).unwrap();
        assert!(why(&mut desktop, Mode::Desktop).contains("notes: not a file"));
        assert_eq!(desktop.kind("manifest.json").unwrap(), None);
        let mut wrong = binaries(System::Windows, Mode::Desktop, "");
        assert!(why(&mut wrong, Mode::Desktop).contains("xiu.exe: not a file"));
        let mut text = Fake::default();
        for name in ["liminal-xiu", "xiu"] {
            text.create(name, &program(System::Windows, ""), true)
                .unwrap();
        }
        assert!(why(&mut text, Mode::Desktop).contains("xiu: not a program for linux-x86_64"));
        assert!(is_program(&program(System::Windows, ""), System::Windows));
        assert!(!is_program(b"MZ", System::Windows));
    }

    #[test]
    fn a_windows_program_brings_its_c_runtime() {
        let why = |bytes: &[u8]| {
            let mut folder = binaries(System::Windows, Mode::Desktop, "");
            folder.remove_file("xiu.exe").unwrap();
            folder.create("xiu.exe", bytes, true).unwrap();
            let metadata = sample().to_string();
            let build = Build {
                version: Version::parse("1.2.0.7").unwrap(),
                system: System::Windows,
                mode: Mode::Desktop,
                cargo_toml: "[workspace.package]\nversion = \"1.2.0\"\n",
                source: Source {
                    metadata: &metadata,
                    locked: &sample_lock(),
                    texts: &sample_texts,
                },
            };
            make(&mut folder, &build).unwrap_err().to_string()
        };
        // the sample's metadata is for Linux: a good program comes that far
        assert!(why(&program(System::Windows, "")).starts_with("cargo metadata:"));
        assert_eq!(
            why(&pe::tests::program(
                &["kernel32.dll", "VCRUNTIME140.dll"],
                &[]
            )),
            "xiu.exe: it needs VCRUNTIME140.dll; build with -C target-feature=+crt-static"
        );
        assert!(why(&pe::tests::program(&[], &["msvcp140.dll"])).contains("it needs msvcp140.dll"));
        let good = program(System::Windows, "");
        assert_eq!(
            why(&good[..0x90]),
            "xiu.exe: its import table cannot be read"
        );
    }

    #[test]
    fn a_build_by_another_rust_is_refused() {
        let with =
            |commit: &str| [&b"\0.rs/rustc/x/rustc/"[..], commit.as_bytes(), b"/library"].concat();
        assert_eq!(rust_commit(&with(RUST_COMMIT)), Some(RUST_COMMIT));
        assert_eq!(rust_commit(b"/rustc/ 1.100"), None);
        for (commit, good) in [(RUST_COMMIT, true), (&"5".repeat(40), false)] {
            let mut folder = binaries(System::Linux, Mode::Desktop, "");
            let mut program = folder.read("xiu").unwrap();
            program.extend(with(commit));
            folder.remove_file("xiu").unwrap();
            folder.create("xiu", &program, true).unwrap();
            let made = run(&mut folder, "1.2.0.7", Mode::Desktop);
            assert_eq!(made.is_ok(), good, "{commit}");
            if let Err(why) = made {
                assert!(
                    why.to_string()
                        .contains("xiu: built with another Rust (555"),
                    "{why}"
                );
            }
        }
    }

    #[test]
    fn the_build_is_made_from_its_cargo_version() {
        let mut folder = binaries(System::Linux, Mode::Desktop, "");
        let error = run_with(&mut folder, "1.2.0.7", Mode::Desktop, "0.23.6")
            .unwrap_err()
            .to_string();
        assert_eq!(error, "Cargo.toml is 0.23.6: the build 1.2.0.7 needs 1.2.0");
        let error = run_with(&mut folder, "1.2.0.7", Mode::Desktop, "1.2.0-alpha")
            .unwrap_err()
            .to_string();
        let want =
            "Cargo.toml is 1.2.0-alpha, which is not a release: the build 1.2.0.7 needs 1.2.0";
        assert_eq!(error, want);
        let error = run(&mut folder, "1.2.1.7", Mode::Desktop)
            .unwrap_err()
            .to_string();
        assert!(error.contains("odd SUB"));
    }

    #[test]
    fn a_changed_manifest_is_refused() {
        let good = String::from_utf8(made("1.2.0.7").read("manifest.json").unwrap()).unwrap();
        let read = |text: &str| Manifest::read(text.as_bytes(), &FLAT);
        read(&good).unwrap();
        let hash = good.split("\"sha256\": \"").nth(1).unwrap()[..64].to_owned();
        for (from, to, why) in [
            ("\"format\": 1", "\"format\": 2", "format 1"),
            ("\"1.2.0.7\"", "\"1.2.1.7\"", "odd SUB"),
            (
                "\"cargo_version\": \"1.2.0\"",
                "\"cargo_version\": \"1.2.2\"",
                "not Cargo's",
            ),
            ("  \"format\"", " \"format\"", "not in the form"),
            (
                "\"path\": \"NOTICES.txt\"",
                "\"path\": \"../NOTICES.txt\"",
                "or ..",
            ),
            (
                "\"path\": \"NOTICES.txt\"",
                "\"path\": \"/NOTICES.txt\"",
                "absolute",
            ),
            (
                "\"path\": \"NOTICES.txt\"",
                "\"path\": \"XIU\"",
                "same name as",
            ),
            (
                "\"path\": \"NOTICES.txt\"",
                "\"path\": \"Manifest.json\"",
                "cannot name itself",
            ),
            (
                "\"path\": \"NOTICES.txt\"",
                "\"path\": \"zzz\"",
                "not in the form",
            ),
            ("\"path\": \"xiu\"", "\"path\": \"xiv\"", "xiu is missing"),
            ("\"runs\": false", "\"runs\": true", "wrongly marked"),
            (
                "\"mode\": \"desktop\"",
                "\"mode\": \"other\"",
                "unknown variant",
            ),
            (
                "\"mode\": \"desktop\"",
                "\"mode\": \"desktop\",\n  \"more\": 1",
                "unknown field",
            ),
            (&hash, "00", "not a SHA-256"),
        ] {
            assert!(good.contains(from), "{from}");
            let error = read(&good.replacen(from, to, 1)).unwrap_err().to_string();
            assert!(error.contains(why), "{to}: {error}");
        }
    }
}
