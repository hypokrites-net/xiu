//! The notices: every crate linked into the shipped programs, with its version, its licence expression, the side of
//! it that is taken and its licence texts. The crates come from `cargo metadata`, which reads the manifests in
//! Cargo's local registry; each has to be in the lock file as well. What no package brings along is in `texts`.
//!
//! There are two files of them. A release has the notices of its own programs, and stops where a text is missing.
//! `THIRD-PARTY-NOTICES.md` in the repository is for the programs of both systems, and names what is missing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

use serde::Deserialize;

use crate::manifest::{Mode, System};
use crate::pins::Locked;
use crate::texts::{ALSO, KEPT, PARTS, RUST, RUST_VERSION};
use crate::version::Version;
use crate::{Refused, Result, licence};

/// The licence of Xiu itself.
pub const OWN: &str = include_str!("../../../LICENSE");

/// The part of `cargo metadata --format-version 1` that is needed.
#[derive(Deserialize)]
pub struct Metadata {
    packages: Vec<Package>,
    resolve: Option<Resolve>,
}

#[derive(Deserialize)]
pub struct Package {
    id: String,
    pub name: String,
    pub version: String,
    source: Option<String>,
    license: Option<String>,
    repository: Option<String>,
    /// The package's Cargo.toml: its licence texts are beside it.
    pub manifest_path: String,
    targets: Vec<Target>,
    dependencies: Vec<Declared>,
}

#[derive(Deserialize)]
struct Target {
    kind: Vec<String>,
    name: String,
}

#[derive(Deserialize)]
struct Declared {
    kind: Option<String>,
    target: Option<String>,
    optional: bool,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<Dep>,
}

#[derive(Deserialize)]
struct Dep {
    pkg: String,
    dep_kinds: Vec<DepKind>,
}

#[derive(Deserialize)]
struct DepKind {
    kind: Option<String>,
    target: Option<String>,
}

/// The licence texts of one package: file name and content.
pub type Texts<'a> = dyn Fn(&Package) -> Result<Vec<(String, String)>> + 'a;

/// What the notices are made from.
pub struct Source<'a> {
    pub metadata: &'a str,
    pub locked: &'a [Locked],
    pub texts: &'a Texts<'a>,
}

/// The conditions a direct dependency of our programs can have, for one system and for the other.
fn conditions(system: System) -> [&'static [&'static str]; 2] {
    let linux: &[&str] = &["cfg(target_os = \"linux\")", "cfg(unix)"];
    let windows: &[&str] = &["cfg(windows)"];
    match system {
        System::Linux => [linux, windows],
        System::Windows => [windows, linux],
    }
}

/// A crate that is linked into a program.
#[derive(Debug, PartialEq, Eq)]
struct Crate {
    /// Name and version.
    name: String,
    licence: String,
    taken: String,
    texts: Vec<String>,
    /// It is one of Xiu's own: a text beside it is of what others made in it.
    own: bool,
    repository: String,
}

/// A text whatever its line ends are, without blank space around it.
fn plain(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

/// The crates in these programs, by name and version. `version` is what Cargo has to call the programs' crates.
fn linked(
    version: Option<Version>,
    system: System,
    programs: &[&str],
    source: &Source,
) -> Result<Vec<Crate>> {
    let data: Metadata = serde_json::from_str(source.metadata)
        .map_err(|e| Refused::one(format!("cargo metadata: {e}")))?;
    let Some(resolve) = &data.resolve else {
        return Err(Refused::one(
            "cargo metadata: made with --no-deps, it does not say what is linked",
        ));
    };
    let packages: BTreeMap<&str, &Package> =
        data.packages.iter().map(|p| (p.id.as_str(), p)).collect();
    let nodes: BTreeMap<&str, &Node> = resolve.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let find = |id: &str| match (packages.get(id), nodes.get(id)) {
        (Some(p), Some(n)) => Ok((*p, *n)),
        _ => Err(Refused::one(format!(
            "cargo metadata: {id} is not described"
        ))),
    };

    let mut why = Vec::new();
    // (package, linked in or only used by the build)
    let mut open: Vec<(&str, bool)> = Vec::new();
    for program in programs {
        let makes = |t: &Target| t.name == *program && t.kind.iter().any(|k| k == "bin");
        let own = |p: &&Package| p.source.is_none() && p.targets.iter().any(makes);
        let Some(package) = data.packages.iter().find(own) else {
            why.push(format!(
                "cargo metadata: no crate of the workspace makes {program}"
            ));
            continue;
        };
        if let Some(version) = version
            && package.version != version.cargo()
        {
            why.push(format!(
                "cargo metadata: {} is {}, the build {version} needs {}",
                package.name,
                package.version,
                version.cargo()
            ));
        }
        let [ours, theirs] = conditions(system);
        let (_, node) = find(&package.id)?;
        // cargo lists every condition of a crate that is there for one of them: only a crate that has no other
        // reason tells the system
        let resolved = |set: &[&str]| {
            let only = |k: &DepKind| k.target.as_deref().is_some_and(|t| set.contains(&t));
            node.deps
                .iter()
                .any(|d| !d.dep_kinds.is_empty() && d.dep_kinds.iter().all(only))
        };
        let declared = package.dependencies.iter().any(|d| {
            d.kind.is_none()
                && !d.optional
                && d.target.as_deref().is_some_and(|t| ours.contains(&t))
        });
        if resolved(theirs) || (declared && !resolved(ours)) {
            why.push(format!(
                "cargo metadata: {} is not resolved for {}; use --filter-platform {}",
                package.name,
                system.name(),
                system.target()
            ));
        }
        open.push((&package.id, true));
    }
    Refused::unless_empty(std::mem::take(&mut why))?;

    let mut linked: BTreeSet<&str> = BTreeSet::new();
    let mut building: BTreeSet<&str> = BTreeSet::new();
    while let Some((id, mut links)) = open.pop() {
        let (package, node) = find(id)?;
        // a procedural macro runs in the compiler: what it uses is not in the program
        links &= !package
            .targets
            .iter()
            .any(|t| t.kind.iter().any(|k| k == "proc-macro"));
        if !if links { &mut linked } else { &mut building }.insert(id) {
            continue;
        }
        for dep in &node.deps {
            if dep.dep_kinds.iter().any(|k| k.kind.is_none()) {
                open.push((&dep.pkg, links));
            }
            if dep
                .dep_kinds
                .iter()
                .any(|k| k.kind.as_deref() == Some("build"))
            {
                open.push((&dep.pkg, false));
            }
        }
    }

    // the rule holds for the build's own crates too, the file lists what is linked
    let mut crates = BTreeMap::new();
    for id in linked.union(&building) {
        let package = packages[id];
        let name = format!("{} {}", package.name, package.version);
        let lock = Locked {
            name: package.name.clone(),
            version: package.version.clone(),
            source: package.source.clone(),
        };
        if !source.locked.contains(&lock) {
            why.push(format!("{name}: not in Cargo.lock from the same source"));
        }
        let Some(expression) = package.license.as_deref().filter(|l| !l.trim().is_empty()) else {
            why.push(format!("{name}: its manifest names no licence"));
            continue;
        };
        let mut taken = match licence::taken(expression) {
            Ok(taken) => taken,
            Err(error) => {
                why.push(format!("{name}: licence {expression:?}: {error}"));
                continue;
            }
        };
        if !linked.contains(id) {
            continue;
        }
        let own = package.source.is_none();
        let also = ALSO.iter().find(|a| a.name == package.name);
        let kept = KEPT.iter().find(|k| k.name == package.name);
        for looked_at in also
            .map(|a| a.version)
            .into_iter()
            .chain(kept.map(|k| k.version))
        {
            if looked_at != package.version {
                why.push(format!(
                    "{name}: its licence texts were looked at in {looked_at}; look again and change texts.rs"
                ));
            }
        }
        let mut found = (source.texts)(package)?;
        found.retain(|(file, _)| {
            also.is_some_and(|a| a.files.contains(&file.as_str()))
                || !is_of_another_side(file, &taken)
        });
        if let Some(kept) = kept {
            if !found.is_empty() {
                why.push(format!(
                    "{name}: its package has a licence text now; take it out of texts.rs"
                ));
            }
            taken = kept.taken.into();
            found.push((String::new(), kept.text.into()));
        }
        let texts: Vec<String> = found.iter().map(|(_, text)| plain(text)).collect();
        if own && texts.is_empty() == PARTS.iter().any(|p| p.name == package.name) {
            why.push(format!(
                "{name}: the texts beside it and what texts.rs says of it do not fit"
            ));
        }
        let found = Crate {
            name,
            licence: expression.into(),
            taken,
            texts,
            own,
            repository: package.repository.clone().unwrap_or_default(),
        };
        crates.insert(
            (package.name.as_str(), package.version.as_str(), *id),
            found,
        );
    }
    Refused::unless_empty(why)?;
    Ok(crates.into_values().collect())
}

/// The notices file of a release for these programs, without the suffix `.exe`. It has every text.
pub fn notices(
    version: Version,
    system: System,
    programs: &[&str],
    source: &Source,
) -> Result<String> {
    let crates = linked(Some(version), system, programs, source)?;
    let missing = |c: &&Crate| !c.own && c.texts.is_empty();
    let why = crates.iter().filter(missing).map(|c| {
        format!(
            "{}: no licence text is known, and the programs need it: see crates/xiu-package/texts/README.md",
            c.name
        )
    });
    Refused::unless_empty(why.collect())?;
    let mut out = format!(
        "# Notices of Xiu {version} for {}\n\nXiu itself is under this licence:\n\n```text\n{}\n```\n\n\
         The rest of this file is about what others made in the programs {}.\n",
        system.name(),
        plain(OWN),
        programs.join(", ")
    );
    write(&mut out, &[(system, crates)]);
    Ok(out)
}

/// `THIRD-PARTY-NOTICES.md`, for the programs of both systems, and the crates whose text is missing. Each system has
/// the metadata that Cargo gives for it.
pub fn third_party(sources: &[(System, Source); 2]) -> Result<(String, Vec<String>)> {
    let mut systems = Vec::new();
    for (system, source) in sources {
        let programs = Mode::Desktop.programs(*system);
        systems.push((*system, linked(None, *system, programs, source)?));
    }
    let is_linked = |name: &str| {
        systems
            .iter()
            .any(|(_, c)| c.iter().any(|c| c.name == name))
    };
    let looked_at = KEPT.iter().map(|k| (k.name, k.version));
    let looked_at = looked_at.chain(ALSO.iter().map(|a| (a.name, a.version)));
    let stale = looked_at
        .map(|(name, version)| format!("{name} {version}"))
        .filter(|name| !is_linked(name))
        .map(|name| format!("texts.rs: {name} is not in the programs"));
    Refused::unless_empty(stale.collect())?;

    let mut out = String::from(
        "# Third-party notices\n\n\
         Xiu is under the [BSD 3-Clause License](LICENSE). This page names what others made in the programs \
         `liminal-xiu`,\n`xiu` and `xiu-package`, and has their licence texts. `xiu-package notices` writes it from \
         `Cargo.lock` and the crates'\nown packages: do not change it by hand \
         ([how](CONTRIBUTING.md#licences-of-libraries)).\n",
    );
    let missing = write(&mut out, &systems);
    let mut rest: Vec<String> = Vec::new();
    for locked in sources[0].1.locked {
        let name = format!("{} {}", locked.name, locked.version);
        if locked.source.is_some() && !is_linked(&name) {
            rest.push(name);
        }
    }
    let _ = write!(
        out,
        "\n{NOT_LINKED}\n\n`Cargo.lock` names these crates too. They are for building, for tests or for other \
         systems.\n\n"
    );
    for name in rest {
        let _ = writeln!(out, "- {name}");
    }
    Ok((out, missing))
}

const LINKED: &str = "## Crates in the programs";
const NOT_LINKED: &str = "## Not in the programs";

/// The crates from elsewhere that a page of [`third_party`] names, linked or not, as name and version.
pub fn named(page: &str) -> BTreeSet<String> {
    let part = |title: &'static str| {
        page.lines()
            .skip_while(move |l| *l != title)
            .skip(1)
            .take_while(|l| !l.starts_with("## "))
    };
    let linked = part(LINKED)
        .filter_map(|l| l.strip_prefix("| ")?.split(" | ").next())
        .skip(1)
        .filter(|l| !l.starts_with("---"));
    let not = part(NOT_LINKED).filter_map(|l| l.strip_prefix("- "));
    linked.chain(not).map(str::to_owned).collect()
}

/// What is in the programs and under which terms, then the texts. Returns the crates that have none.
fn write(out: &mut String, systems: &[(System, Vec<Crate>)]) -> Vec<String> {
    let one = systems.len() == 1;
    let table = |out: &mut String, first: &str, rows: &BTreeMap<String, Row>| {
        let more = if one { ["", ""] } else { [" In |", " --- |"] };
        let _ = writeln!(out, "| {first} | Licence | Taken |{}", more[0]);
        let _ = writeln!(out, "| --- | --- | --- |{}", more[1]);
        for (name, row) in rows {
            let _ = write!(out, "| {name} | {} | {} |", row.licence, row.taken);
            let _ = match row.systems[..] {
                _ if one => writeln!(out),
                [System::Linux] => writeln!(out, " Linux |"),
                [System::Windows] => writeln!(out, " Windows |"),
                _ => writeln!(out, " both |"),
            };
        }
    };
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut missing = BTreeSet::new();
    let mut parts = BTreeSet::new();
    for (system, crates) in systems {
        for c in crates {
            for text in &c.texts {
                texts
                    .entry(text.clone())
                    .or_default()
                    .insert(c.name.clone());
            }
            if c.own {
                parts.extend(
                    PARTS
                        .iter()
                        .filter(|p| c.name.split(' ').next() == Some(p.name))
                        .map(|p| p.name),
                );
                continue;
            }
            if c.texts.is_empty() {
                missing.insert(format!("{}, {}: {}", c.name, c.licence, c.repository));
            }
            let row = Row::new(&c.licence, &c.taken);
            rows.entry(c.name.clone())
                .or_insert(row)
                .systems
                .push(*system);
        }
    }
    let _ = writeln!(out, "\n{LINKED}\n");
    table(out, "Crate", &rows);
    for also in &ALSO {
        let name = format!("{} {}", also.name, also.version);
        if rows.contains_key(&name) {
            let _ = writeln!(out, "\n`{name}`: {}", also.what);
        }
    }

    let _ = writeln!(
        out,
        "\n## Rust's standard library\n\nIt is in every program. These are its parts in Rust {RUST_VERSION}. The \
         notices of another release are in its\ninstallation, in `share/doc/rust`.\n"
    );
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for library in &RUST {
        let name = format!("{} {}", library.name, library.version);
        for (system, _) in systems {
            if library.linux_only && *system != System::Linux {
                continue;
            }
            let row = Row::new(library.licence, library.taken);
            rows.entry(name.clone())
                .or_insert(row)
                .systems
                .push(*system);
            for text in library.texts {
                let of = texts.entry(plain(text)).or_default();
                of.insert(format!("{name} (in Rust)"));
            }
        }
    }
    table(out, "Part", &rows);

    if !parts.is_empty() {
        let _ = writeln!(
            out,
            "\n## In Xiu's own crates\n\n| Crate | What | Licence |\n| --- | --- | --- |"
        );
        for part in PARTS.iter().filter(|p| parts.contains(p.name)) {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} |",
                part.name, part.what, part.licence
            );
        }
    }
    if !missing.is_empty() {
        let _ = writeln!(
            out,
            "\n## Texts that are missing\n\nThe packages of these crates have no licence text, and it is not here \
             yet. Programs that are handed out need it.\n"
        );
        for name in &missing {
            let _ = writeln!(out, "- {name}");
        }
    }
    let _ = writeln!(out, "\n## Licence texts");
    let mut texts: Vec<(Vec<String>, String)> = texts
        .into_iter()
        .map(|(text, of)| (of.into_iter().collect(), text))
        .collect();
    texts.sort();
    for (of, text) in texts {
        // a fence that the text does not have
        let fence = if text.contains("```") { "~~~~" } else { "```" };
        let _ = write!(
            out,
            "\n### {}\n\n{fence}text\n{text}\n{fence}\n",
            of.join(", ")
        );
    }
    missing.into_iter().collect()
}

struct Row {
    licence: String,
    taken: String,
    systems: Vec<System>,
}

impl Row {
    fn new(licence: &str, taken: &str) -> Self {
        Self {
            licence: licence.into(),
            taken: taken.into(),
            systems: Vec::new(),
        }
    }
}

/// The licence texts of a package: beside its manifest, beside a file in its sources that has a licence of its own
/// (`data.LICENSE`), and for a crate fetched by git beside its workspace.
pub fn texts(package: &Package) -> Result<Vec<(String, String)>> {
    let mut found = Vec::new();
    let read = |folder: &Path, found: &mut Vec<_>| {
        texts_in(folder, found)
            .map_err(|e| Refused::one(format!("{}: its package folder: {e}", package.name)))
    };
    let folder = Path::new(&package.manifest_path)
        .parent()
        .unwrap_or(Path::new(""));
    read(folder, &mut found)?;
    if let Some(also) = ALSO.iter().find(|a| a.name == package.name) {
        for file in also.files {
            let no = |why: String| Refused::one(format!("{}: {file}: {why}", package.name));
            let mut text =
                std::fs::read_to_string(folder.join(file)).map_err(|e| no(e.to_string()))?;
            if file.ends_with(".xml") {
                text = notice_in(&text).ok_or_else(|| no("it has no notice".into()))?;
            }
            found.push(((*file).into(), text));
        }
    }
    if package
        .source
        .as_deref()
        .is_some_and(|s| s.starts_with("git+"))
    {
        let workspace = |f: &&Path| f.join("Cargo.lock").is_file();
        if let Some(root) = folder.ancestors().skip(1).take(4).find(workspace) {
            read(root, &mut found)?;
        }
    }
    let mut open = vec![folder.join("src")];
    while let Some(folder) = open.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                open.push(entry.path());
            }
        }
        read(&folder, &mut found)?;
    }
    Ok(found)
}

/// What the description of a protocol says in its element `copyright`.
fn notice_in(xml: &str) -> Option<String> {
    let text = xml.split_once("<copyright>")?.1;
    let text = text.split_once("</copyright>")?.0.trim();
    let text = text.strip_prefix("<![CDATA[").unwrap_or(text);
    let text = text.strip_suffix("]]>").unwrap_or(text);
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    Some(lines.join("\n"))
}

fn texts_in(folder: &Path, found: &mut Vec<(String, String)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let file = entry.file_name().to_string_lossy().into_owned();
        if is_text(&file) && entry.file_type()?.is_file() {
            let bytes = std::fs::read(entry.path())?;
            found.push((file, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
    Ok(())
}

/// Whether this licence text is called after a licence that is not taken, as `LICENSE-APACHE` is where MIT is.
fn is_of_another_side(file: &str, taken: &str) -> bool {
    let name = file.to_ascii_uppercase();
    [
        ("GPL", "GPL"),
        ("APACHE", "Apache-2.0"),
        ("MIT", "MIT"),
        ("ZLIB", "Zlib"),
        ("UNLICENSE", "Unlicense"),
    ]
    .iter()
    .any(|(word, licence)| name.contains(word) && !taken.contains(licence))
}

/// Whether a file of a package is a licence text or a notice.
fn is_text(file: &str) -> bool {
    let name = file.to_ascii_uppercase();
    // `license.rs` is code
    if name.ends_with(".RS") {
        return false;
    }
    if name.ends_with(".LICENSE") || name.ends_with(".NOTICE") {
        return true;
    }
    [
        "LICENSE",
        "LICENCE",
        "COPYING",
        "COPYRIGHT",
        "NOTICE",
        "UNLICENSE",
    ]
    .iter()
    .any(|w| name.starts_with(w))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};

    pub const LOG: &str = "registry+https://example.org/index";

    fn package(name: &str, licence: Option<&str>, kind: &str, own: bool) -> Value {
        json!({
            "id": name, "name": name, "version": if own { "1.2.0" } else { "0.4.2" },
            "source": if own { None } else { Some(LOG) }, "license": licence,
            "manifest_path": format!("{name}/Cargo.toml"),
            "targets": [{ "kind": [kind], "name": if name == "app" { "liminal-xiu" } else if name == "cli" { "xiu" } else { name } }],
            "dependencies": [],
        })
    }

    fn dep(name: &str, kind: Option<&str>, target: Option<&str>) -> Value {
        json!({ "pkg": name, "dep_kinds": [{ "kind": kind, "target": target }] })
    }

    /// The program links `log` and `x11`, builds with `cc`, tests with `quick` and runs the macro `derive`, which
    /// uses `syn`.
    pub fn sample() -> Value {
        let mut app = package("app", Some("BSD-3-Clause"), "bin", true);
        app["dependencies"] = json!([
            { "kind": null, "target": "cfg(target_os = \"linux\")", "optional": false },
            { "kind": null, "target": "cfg(windows)", "optional": false },
        ]);
        // a crate for every system that one of them needs with other features
        let mut log = dep("log", None, None);
        let more = json!({ "kind": null, "target": "cfg(windows)" });
        log["dep_kinds"].as_array_mut().unwrap().push(more);
        json!({
            "packages": [
                app, package("cli", Some("BSD-3-Clause"), "bin", true),
                package("log", Some("MIT OR Apache-2.0"), "lib", false),
                package("x11", Some("GPL-2.0-only OR Zlib"), "lib", false),
                package("cc", Some("MIT"), "lib", false), package("quick", Some("GPL-3.0-only"), "lib", false),
                package("derive", Some("MIT"), "proc-macro", false), package("syn", Some("ISC"), "lib", false),
            ],
            "resolve": { "nodes": [
                { "id": "app", "deps": [
                    log, dep("x11", None, Some("cfg(target_os = \"linux\")")),
                    dep("cc", Some("build"), None), dep("quick", Some("dev"), None), dep("derive", None, None),
                ]},
                { "id": "cli", "deps": [dep("log", None, None)] },
                { "id": "log", "deps": [] }, { "id": "x11", "deps": [] }, { "id": "cc", "deps": [] },
                { "id": "quick", "deps": [] }, { "id": "derive", "deps": [dep("syn", None, None)] },
                { "id": "syn", "deps": [] },
            ]},
        })
    }

    pub fn sample_lock() -> Vec<Locked> {
        let one = |name: &str, own: bool| Locked {
            name: name.into(),
            version: if own { "1.2.0" } else { "0.4.2" }.into(),
            source: (!own).then(|| LOG.into()),
        };
        let mut all: Vec<_> = ["log", "x11", "cc", "quick", "derive", "syn"]
            .map(|n| one(n, false))
            .into();
        all.extend([one("app", true), one("cli", true)]);
        all
    }

    pub fn sample_texts(package: &Package) -> Result<Vec<(String, String)>> {
        let file = |name: &str, text: &str| (name.to_owned(), text.to_owned());
        Ok(match package.name.as_str() {
            "log" => vec![
                file("LICENSE-MIT", "Permission\r\nis granted. \r\n"),
                file("LICENSE-APACHE", "Terms and conditions"),
            ],
            "x11" => vec![
                file("LICENSE-GPL", "copyleft"),
                file("LICENSE", "\nPermission\nis granted.\n"),
            ],
            _ => vec![],
        })
    }

    fn run(data: &Value, system: System) -> Result<String> {
        let metadata = data.to_string();
        let source = Source {
            metadata: &metadata,
            locked: &sample_lock(),
            texts: &sample_texts,
        };
        notices(
            Version::parse("1.2.0.7").unwrap(),
            system,
            &["liminal-xiu", "xiu"],
            &source,
        )
    }

    fn why(data: &Value) -> String {
        run(data, System::Linux).unwrap_err().to_string()
    }

    #[test]
    fn the_notices_list_what_is_linked_and_only_that() {
        let text = run(&sample(), System::Linux).unwrap();
        assert!(text.starts_with("# Notices of Xiu 1.2.0.7 for linux-x86_64\n"));
        assert!(text.contains(&plain(OWN)), "{text}");
        let crates = "\n## Crates in the programs\n\n| Crate | Licence | Taken |\n| --- | --- | --- |\n\
            | log 0.4.2 | MIT OR Apache-2.0 | MIT |\n| x11 0.4.2 | GPL-2.0-only OR Zlib | Zlib |\n\n## Rust";
        assert!(text.contains(crates), "{text}");
        // one text for both crates that have it, whatever its line ends, and none of a side that is not taken
        let one = "\n### log 0.4.2, x11 0.4.2\n\n```text\nPermission\nis granted.\n```\n";
        assert!(text.contains(one), "{text}");
        for not in ["copyleft", "Terms and conditions", "app 1.2.0", "missing"] {
            assert!(!text.contains(not), "{not}");
        }
    }

    #[test]
    fn rusts_own_library_is_in_the_notices() {
        for (system, unwinder) in [(System::Linux, true), (System::Windows, false)] {
            let mut data = sample();
            if system == System::Windows {
                data["resolve"]["nodes"][0]["deps"][1] = dep("x11", None, Some("cfg(windows)"));
            }
            let text = run(&data, system).unwrap();
            for library in &RUST {
                let name = format!("{} {}", library.name, library.version);
                let there = !library.linux_only || unwinder;
                assert_eq!(text.contains(&format!("| {name} | ")), there, "{name}");
                assert_eq!(text.contains(&format!("{name} (in Rust)")), there, "{name}");
                for part in library.texts.iter().filter(|_| there) {
                    assert!(text.contains(&plain(part)), "{name}");
                }
            }
        }
    }

    /// The same package under the name of one that `texts.rs` knows.
    fn renamed(name: &str, version: &str) -> (Value, Vec<Locked>) {
        let mut data = sample();
        data["packages"][3]["name"] = json!(name);
        data["packages"][3]["version"] = json!(version);
        let mut lock = sample_lock();
        let x11 = lock.iter_mut().find(|l| l.name == "x11").unwrap();
        (x11.name, x11.version) = (name.into(), version.into());
        (data, lock)
    }

    fn run_renamed(name: &str, version: &str, texts: &Texts) -> Result<String> {
        let (data, locked) = renamed(name, version);
        let metadata = data.to_string();
        let source = Source {
            metadata: &metadata,
            locked: &locked,
            texts,
        };
        let version = Version::parse("1.2.0.7").unwrap();
        notices(version, System::Linux, &["liminal-xiu", "xiu"], &source)
    }

    #[test]
    fn a_crate_without_a_text_stops_the_release() {
        let error = run_renamed("else", "0.4.2", &sample_texts).unwrap_err();
        let want = "else 0.4.2: no licence text is known, and the programs need it";
        assert!(error.to_string().contains(want), "{error}");
        // the text of the other side does not do
        let texts = |p: &Package| match p.name.as_str() {
            "else" => Ok(vec![("LICENSE-GPL".into(), "copyleft".into())]),
            _ => sample_texts(p),
        };
        let error = run_renamed("else", "0.4.2", &texts).unwrap_err();
        assert!(error.to_string().contains(want), "{error}");
    }

    #[test]
    fn a_kept_text_stands_for_the_version_it_was_looked_up_for() {
        for kept in &KEPT {
            let text = run_renamed(kept.name, kept.version, &sample_texts).unwrap();
            let row = format!(
                "| {} {} | GPL-2.0-only OR Zlib | {} |",
                kept.name, kept.version, kept.taken
            );
            assert!(text.contains(&row), "{row}");
            assert!(text.contains(&plain(kept.text)), "{}", kept.name);
            let error = run_renamed(kept.name, "99.0.0", &sample_texts).unwrap_err();
            assert!(error.to_string().contains("look again"), "{error}");
        }
        // it has a text of its own at last
        let texts = |p: &Package| match p.name.as_str() {
            "log" => sample_texts(p),
            _ => Ok(vec![("LICENSE".into(), "new".into())]),
        };
        let error = run_renamed(KEPT[0].name, KEPT[0].version, &texts).unwrap_err();
        assert!(error.to_string().contains("take it out"), "{error}");
    }

    #[test]
    fn a_part_under_another_licence_brings_its_text_and_is_explained() {
        for also in &ALSO {
            let texts = |p: &Package| match p.name.as_str() {
                "log" | "app" | "cli" => sample_texts(p),
                _ => {
                    let mut texts = vec![("LICENSE".into(), "its own".into())];
                    texts.extend(also.files.iter().map(|f| ((*f).into(), format!("of {f}"))));
                    Ok(texts)
                }
            };
            let text = run_renamed(also.name, also.version, &texts).unwrap();
            assert!(text.contains(also.what), "{text}");
            assert!(text.contains("\nits own\n"), "{text}");
            for file in also.files {
                assert!(text.contains(&format!("\nof {file}\n")), "{file}");
            }
            let error = run_renamed(also.name, "99.0.0", &texts).unwrap_err();
            assert!(error.to_string().contains("look again"), "{error}");
        }
    }

    #[test]
    fn the_notice_of_a_protocol_is_taken_out_of_its_description() {
        let xml = "<protocol name=\"a\">\r\n  <copyright>\r\n    Copyright A\r\n\r\n    Free.\r\n  </copyright>\r\n  <b/>";
        assert_eq!(notice_in(xml).unwrap(), "Copyright A\n\nFree.");
        let xml = "<copyright><![CDATA[\n    B\n    C\n    ]]></copyright>";
        assert_eq!(plain(&notice_in(xml).unwrap()), "B\nC");
        assert_eq!(notice_in("<protocol/>"), None);
    }

    fn root(file: &str) -> String {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        text.replace("\r\n", "\n")
    }

    /// The names of the crates. Beside them is a file that says where the page renderer is copied from.
    fn crates_in(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_dir())
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect()
    }

    /// Without Cargo's metadata this sees a crate that came, went or changed its version. The whole page is compared
    /// by `xiu-package notices --check`.
    #[test]
    fn the_page_names_the_crates_of_the_lock_file() {
        let page = root("THIRD-PARTY-NOTICES.md");
        let locked = crate::pins::lock(&root("Cargo.lock")).unwrap();
        let elsewhere = locked.iter().filter(|l| l.source.is_some());
        let want: BTreeSet<_> = elsewhere
            .map(|l| format!("{} {}", l.name, l.version))
            .collect();
        let there = named(&page);
        let differ: Vec<_> = want.symmetric_difference(&there).collect();
        assert!(
            differ.is_empty(),
            "THIRD-PARTY-NOTICES.md is out of date, write it again: {differ:?}"
        );
        for text in KEPT.iter().map(|k| k.text) {
            assert!(page.contains(&plain(text)), "{text}");
        }
        for text in RUST.iter().flat_map(|l| l.texts) {
            assert!(page.contains(&plain(text)), "{text}");
        }
        // of the protocols of Wayland, whose texts are only in the packages
        for holder in ["Kristian Høgsberg", "Ivan Molodetskikh", "Marco Martin"] {
            assert!(page.contains(holder), "{holder}");
        }
    }

    #[test]
    fn one_licence_is_named_everywhere() {
        let licence = root("LICENSE");
        let head = "BSD 3-Clause License\n\nCopyright (c) 2026, hypokrites-net\n";
        assert!(licence.starts_with(head), "{licence}");
        let root_folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(!root_folder.join("LICENSE.md").exists());
        assert!(root("Cargo.toml").contains("\nlicense = \"BSD-3-Clause\"\n"));
        for page in ["README.md", "CONTRIBUTING.md"] {
            assert!(root(page).contains("BSD 3-Clause"), "{page}");
        }
        let mut crates = 0;
        for name in crates_in(&root_folder.join("crates")) {
            let manifest = root(&format!("crates/{name}/Cargo.toml"));
            assert!(manifest.contains("\nlicense.workspace = true\n"), "{name}");
            crates += 1;
        }
        assert!(crates > 20);
    }

    /// The font that it brings along is under a licence we do not take (`OFL-1.1`).
    #[test]
    fn no_window_frame_with_a_font_is_built() {
        let locked = crate::pins::lock(&root("Cargo.lock")).unwrap();
        assert!(!locked.iter().any(|l| l.name == "sctk-adwaita"));
    }

    #[test]
    fn texts_of_data_and_of_a_git_workspace_are_found() {
        let temp = crate::disk::tests::Temp::new("texts");
        let write = |file: &str, text: &str| {
            let file = temp.0.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write("LICENSE.md", "not of this package");
        write("work/Cargo.lock", "");
        write("work/LICENSE.md", "workspace");
        write("work/crates/one/Cargo.toml", "");
        write("work/crates/one/src/data/words.LICENSE", "words");
        write("work/crates/one/src/license.rs", "code");
        write("work/crates/one/NOTICE", "own");
        let of = |source: &str| {
            let mut json = package("one", Some("MIT"), "lib", false);
            json["source"] = json!(source);
            json["manifest_path"] = json!(temp.0.join("work/crates/one/Cargo.toml"));
            let found = texts(&serde_json::from_value(json).unwrap()).unwrap();
            found.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
        };
        assert_eq!(of(LOG), ["own", "words"]);
        assert_eq!(
            of("git+https://example.org/one#1"),
            ["own", "workspace", "words"]
        );
        // what `texts.rs` names in a package is found wherever it is, or the crate is refused
        let of = |name: &str| {
            let mut json = package(name, Some("MIT"), "lib", false);
            json["manifest_path"] = json!(temp.0.join("work/crates/one/Cargo.toml"));
            texts(&serde_json::from_value(json).unwrap())
        };
        let error = of("wayland-client").unwrap_err().to_string();
        assert!(error.contains("wayland-client: wayland.xml: "), "{error}");
        write("work/crates/one/wayland.xml", "<protocol/>");
        let error = of("wayland-client").unwrap_err().to_string();
        assert!(error.contains("it has no notice"), "{error}");
        write(
            "work/crates/one/wayland.xml",
            "<copyright>A\n  B</copyright>",
        );
        let found = of("wayland-client").unwrap();
        assert!(
            found.contains(&("wayland.xml".into(), "A\nB".into())),
            "{found:?}"
        );
    }

    /// What others made in an own crate is named on the page, or the release stops.
    #[test]
    fn a_text_beside_an_own_crate_needs_a_word_on_what_it_is_for() {
        let texts = |p: &Package| match p.name.as_str() {
            "app" => Ok(vec![("LICENSE-OTHER".into(), "of others".into())]),
            _ => sample_texts(p),
        };
        let metadata = sample().to_string();
        let source = Source {
            metadata: &metadata,
            locked: &sample_lock(),
            texts: &texts,
        };
        let version = Version::parse("1.2.0.7").unwrap();
        let error = notices(version, System::Linux, &["liminal-xiu"], &source).unwrap_err();
        assert!(
            error.to_string().contains("what texts.rs says of it"),
            "{error}"
        );
    }

    /// The copied crates hold text and data of others: the notices have what goes with it.
    #[test]
    fn the_copied_crates_bring_their_notices() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut with_texts = Vec::new();
        for name in crates_in(&crates) {
            let mut json = package(&name, Some("BSD-3-Clause"), "lib", true);
            json["manifest_path"] = json!(crates.join(&name).join("Cargo.toml"));
            for (_, text) in texts(&serde_json::from_value(json).unwrap()).unwrap() {
                with_texts.push((name.clone(), text));
            }
        }
        with_texts.sort();
        let names: Vec<_> = with_texts.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, PARTS.map(|p| p.name));
        let page = root("THIRD-PARTY-NOTICES.md");
        for ((name, text), notice) in with_texts.iter().zip([
            "Copyright © WHATWG",
            "Gerard D.C. Kuiken",
            "Copyright © WHATWG",
            "Microsoft Corporation",
        ]) {
            assert!(text.contains(notice), "{name}");
            assert!(page.contains(&plain(text)), "{name}");
        }
    }

    #[test]
    fn the_order_of_the_metadata_does_not_matter() {
        let mut turned = sample();
        turned["packages"].as_array_mut().unwrap().reverse();
        turned["resolve"]["nodes"].as_array_mut().unwrap().reverse();
        assert_eq!(run(&turned, System::Linux), run(&sample(), System::Linux));
    }

    #[test]
    fn a_forbidden_or_missing_licence_stops_the_release() {
        // 2: log, 3: x11, 4: cc (build only), 7: syn (in a macro)
        for i in [2, 3, 4, 7] {
            let mut data = sample();
            let name = data["packages"][i]["name"].as_str().unwrap().to_owned();
            data["packages"][i]["license"] = json!("MPL-2.0");
            assert!(
                why(&data).contains(&format!("{name} 0.4.2: licence \"MPL-2.0\"")),
                "{name}"
            );
            for none in [json!(null), json!(" ")] {
                data["packages"][i]["license"] = none;
                assert!(
                    why(&data).contains(&format!("{name} 0.4.2: its manifest names no licence"))
                );
            }
        }
    }

    #[test]
    fn metadata_that_does_not_fit_the_build_is_refused() {
        let error = run(&sample(), System::Windows).unwrap_err().to_string();
        assert!(
            error.contains("use --filter-platform x86_64-pc-windows-msvc"),
            "{error}"
        );
        let mut unfiltered = sample();
        let more = dep("log", None, Some("cfg(windows)"));
        unfiltered["resolve"]["nodes"][0]["deps"]
            .as_array_mut()
            .unwrap()
            .push(more);
        assert!(why(&unfiltered).contains("use --filter-platform x86_64-unknown-linux-gnu"));

        let mut data = sample();
        data["packages"][0]["version"] = json!("0.23.6");
        assert!(why(&data).contains("app is 0.23.6, the build 1.2.0.7 needs 1.2.0"));
        let mut data = sample();
        data["packages"][2]["version"] = json!("0.4.3");
        assert!(why(&data).contains("log 0.4.3: not in Cargo.lock"));
        let mut data = sample();
        data["packages"][1]["targets"][0]["name"] = json!("other");
        assert!(why(&data).contains("no crate of the workspace makes xiu"));
        let mut data = sample();
        data["resolve"] = json!(null);
        assert!(why(&data).contains("--no-deps"));
        let mut data = sample();
        data["packages"].as_array_mut().unwrap().remove(2);
        assert!(why(&data).contains("log is not described"));
    }
}
