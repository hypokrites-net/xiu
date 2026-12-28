//! Check the portable skill against the same built-ins and switches the two programs use.
//! No window, command connection, user settings or child processes are needed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use xiu_command::{CompletionValues, Rating, builtins};

const ENTRY: &str = "skill/SKILL.md";
const GUIDE: &str = "skill/references/guide.md";
const COMMANDS: &str = "skill/references/commands.md";

fn repository_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
}

fn documents() -> BTreeMap<PathBuf, String> {
    let root = repository_root();
    let mut dirs = vec![PathBuf::from("skill")];
    let mut docs = BTreeMap::new();
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(root.join(&dir)).unwrap() {
            let entry = entry.unwrap();
            let path = dir.join(entry.file_name());
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "md") {
                docs.insert(path, fs::read_to_string(entry.path()).unwrap());
            }
        }
    }
    assert!(docs.contains_key(Path::new(ENTRY)));
    docs
}

// Resolve links from their own document, including #local and ../sibling.
// Only consult the files shipped in the skill, even if a link points outside it.
fn resolve(from: &Path, file: &str) -> PathBuf {
    if file.is_empty() {
        return from.to_owned();
    }
    let mut target = from.parent().unwrap().to_owned();
    for part in Path::new(file).components() {
        match part {
            Component::Normal(name) => target.push(name),
            Component::CurDir => {}
            Component::ParentDir if target != Path::new("skill") && target.pop() => {}
            _ => panic!("{from:?}: link outside skill: {file}"),
        }
    }
    target
}

fn heading_id(line: &str) -> Option<String> {
    let (hashes, title) = line.split_once(' ')?;
    if !(1..=6).contains(&hashes.len()) || !hashes.bytes().all(|c| c == b'#') {
        return None;
    }
    let mut id = title.trim().to_lowercase();
    id.retain(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    Some(id.replace(' ', "-"))
}

#[test]
fn relative_links_reach_a_skill_file_and_the_named_heading() {
    let docs = documents();
    let mut linked = BTreeSet::new();
    for (from, text) in &docs {
        for tail in text.split("](").skip(1) {
            let (link, _) = tail.split_once(')').expect("unclosed Markdown link");
            if link.contains("://") {
                continue;
            }
            let (file, anchor) = link.split_once('#').unwrap_or((link, ""));
            let target = resolve(from, file);
            let body = docs
                .get(&target)
                .unwrap_or_else(|| panic!("{from:?}: missing {link}"));
            assert!(
                anchor.is_empty() || body.lines().filter_map(heading_id).any(|id| id == anchor),
                "{from:?}: missing heading in {link}"
            );
            if from == Path::new(ENTRY) {
                linked.insert(target);
            }
        }
    }
    for page in [GUIDE, COMMANDS] {
        assert!(
            linked.contains(Path::new(page)),
            "SKILL.md must link to {page}"
        );
    }
}

// The skill uses inline code for invocations, including examples inside tables.
fn spans(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .flat_map(|line| line.split('`').skip(1).step_by(2))
}

#[test]
fn the_guide_allows_only_registry_queries_across_logins() {
    let docs = documents();
    let (_, section) = docs[Path::new(GUIDE)]
        .split_once("### Queries across logins")
        .expect("the guide must say which commands can cross logins");
    let listed: BTreeSet<_> = spans(section.split("\n#").next().unwrap())
        .filter_map(|s| s.strip_prefix("xiu "))
        .map(str::to_owned)
        .collect();
    let queries: BTreeSet<_> = builtins()
        .help()
        .filter(|entry| entry.rating == Rating::Query)
        .map(|entry| entry.name.join(" "))
        .collect();
    assert_eq!(listed, queries);
}

#[test]
fn page_examples_name_existing_inputs_relative_to_the_repository_root() {
    for (path, text) in documents() {
        for span in spans(&text).filter(|s| s.starts_with("liminal-xiu ")) {
            let mut args = span.split_whitespace();
            if args.any(|arg| arg == "--page") {
                let file = Path::new(args.next().expect("--page needs a file"));
                assert!(
                    file.components()
                        .all(|part| matches!(part, Component::Normal(_)))
                        && repository_root().join(file).is_file(),
                    "{path:?}: no repository page in {span}"
                );
            }
        }
    }
}

#[test]
fn xiu_examples_resolve_in_the_client_registry_and_cover_its_help() {
    let registry = builtins();
    let options = client_options();
    let mut seen = BTreeSet::new();
    for (path, text) in documents() {
        for span in spans(&text).filter_map(|s| s.strip_prefix("xiu ")) {
            let mut words = span.split_whitespace().peekable();
            if words.peek() == Some(&"--window") {
                assert!(options.contains("--window"));
                words.next();
                assert!(words.next().is_some(), "{path:?}: missing PID in {span}");
            }
            let args: Vec<_> = words.map(str::to_owned).collect();
            // These options are handled by the client before registry lookup.
            if matches!(args.as_slice(), [arg] if options.contains(arg.as_str())) {
                continue;
            }
            let (command, rest) = registry
                .lookup(&args)
                .unwrap_or_else(|| panic!("{path:?}: unknown command: xiu {span}"));
            // A prefix can itself be registered (profile), or take a verb (tab, scene).
            // Use the registry's completions so a made-up verb cannot hide behind it.
            if let [verb, ..] = rest
                && command.name().len() == 1
                && !options.contains(verb.as_str())
            {
                let choices =
                    registry.complete(&format!("{} ", args[0]), &CompletionValues::default());
                let number =
                    command.usage().contains("<n>") && verb.parse::<usize>().is_ok_and(|n| n > 0);
                assert!(
                    choices.is_empty() || choices.contains(verb) || number,
                    "{path:?}: unknown verb: xiu {span}"
                );
            }
            if path == Path::new(COMMANDS) {
                seen.insert(command.name());
            }
        }
    }
    for entry in registry.help() {
        assert!(
            seen.contains(entry.name),
            "missing example for {}",
            entry.name.join(" ")
        );
    }
}

// xiu-cli has no dependency on the window. Read the quoted switch literals
// in the argument handlers, excluding tests that exercise invalid flags.
fn switches(source: &str) -> impl Iterator<Item = &str> {
    source.split('"').filter(|word| {
        word.starts_with('-')
            && word.contains(|c: char| c.is_ascii_alphabetic())
            && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

// include_str! starts in crates/xiu-cli/tests. Keep source names relative to the repository.
macro_rules! source {
    ($path:literal) => {
        include_str!(concat!("../../../", $path))
    };
}

fn client_options() -> BTreeSet<&'static str> {
    switches(source!("crates/xiu-cli/src/main.rs")).collect()
}

#[test]
fn liminal_xiu_examples_use_and_cover_the_programs_switches() {
    let display = source!("crates/xiu-core/src/cli.rs");
    let classic = source!("crates/xiu-app/src/classic.rs");
    let perf = source!("crates/xiu-app/src/perf.rs");
    let flags: BTreeSet<_> = [display, classic, perf]
        .into_iter()
        .map(|src| src.split("#[cfg(test)]").next().unwrap())
        .flat_map(switches)
        .collect();
    let options = client_options();
    let mut seen = BTreeSet::new();
    for (path, text) in documents() {
        for span in spans(&text) {
            let mut words = span.split_whitespace();
            let Some(first) = words.next() else { continue };
            if first.starts_with("--") {
                assert!(
                    flags.contains(first) || options.contains(first),
                    "{path:?}: unknown switch {first}"
                );
            }
            if first != "liminal-xiu" {
                continue;
            }
            for flag in words.filter(|word| word.starts_with('-')) {
                assert!(
                    flags.contains(flag),
                    "{path:?}: unknown switch {flag} in {span}"
                );
                if path == Path::new(COMMANDS) {
                    seen.insert(flag.to_owned());
                }
            }
        }
    }
    for flag in flags {
        assert!(
            seen.contains(flag),
            "missing liminal-xiu example for {flag}"
        );
    }
}
