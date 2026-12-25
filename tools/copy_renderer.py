"""Copies the page renderer and the moving backgrounds from their own repositories into crates/.

    python tools/copy_renderer.py RENDERER BACKGROUNDS
    python tools/copy_renderer.py --check RENDERER BACKGROUNDS
    python tools/copy_renderer.py --comments RENDERER BACKGROUNDS

RENDERER and BACKGROUNDS are local clones of two repositories that are not public. Both are only read, at the
revisions below. With --check nothing is written: the crates here are compared with what a copy would give, and the
program ends with 1 if they differ.

A copy has a crate's manifest and its sources. The tests stay in the repositories they come from: the `tests` and
`examples` folders, what is under `#[cfg(test)]` or `#[test]`, and the dependencies that only tests use. What the
compiler sees of a crate outside a test is the same on both sides, but for the names of one thread and one function,
and for two places that an older Rust does not know: OLDER_RUST below has them.

Some comments there speak of plans and programs that are not here. renderer_comments.json, beside this script, has
the comments that stand here in their place. To write one anew, change it in crates/ and run the script with
--comments: that writes the file again. A change of anything but a comment is refused.

Both repositories are Xiu's authors' own work, under the 0BSD licence at these revisions. Here the copies are under
the licence of this repository, as every crate, and their manifests and comments say so. Two crates hold parts of the
WHATWG's HTML standard. They keep its notice, in the file LICENSE-WHATWG.
"""

import argparse
import difflib
import hashlib
import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path, PurePosixPath

from comments import program, spans

RENDERER = "173df452d99cd3a1d42c8ed3df280d8a6b1f1de5"
BACKGROUNDS = "eed6a5de101b97fcc367e6f47ea45ca79a88a117"

PAGE = ["css", "display-list", "dom", "engine", "image", "layout", "paint", "parse", "resource", "text"]
# these two hold text of the WHATWG's HTML standard, and their sources say where its notice is
WHATWG = {
    "lhtml-css": ["src/ua.rs"],
    "lhtml-parse": ["src/entities.rs", "src/entities/named.rs", "src/quirks.rs"],
}
NOTICE = "LICENSE-WHATWG"
# what they say there about it, and what it is here: each of these files has one of the two
SAID = [
    (
        "whose notice is in this repository's LICENSE.md. The rest of the file is 0BSD.",
        f"whose notice is in this crate's {NOTICE}.",
    ),
    ("BSD-3-Clause; see LICENSE.md.", f"BSD-3-Clause; see {NOTICE}."),
]
# the licences that the crates name there: ours, and ours with the WHATWG's
LICENCES = ["0BSD", "0BSD AND BSD-3-Clause"]

# names that say something only there: the renderer's for itself, and a function's with an early version in it
OWN_NAME = [
    (re.compile(r"\b\w+-\w+-html's\b"), "The page renderer's"),
    (re.compile(r'"\w+-\w+-html engine"'), '"page renderer engine"'),
    (re.compile(r"\bshade(?:_\d){3}\b"), "plain_shade"),
]
# Rust knows `if let` in the guard of a match only since a later version than the lowest that the README promises. The
# file, what stands there, and the same without such a guard
OLDER_RUST = [
    (
        "lhtml-css/src/computed/specified.rs",
        """\
                match name.as_str() {
                    name if is_math(name) => out.push(math(name, args)),
                    "rgb" | "rgba" | "hsl" | "hsla" | "hwb"
                        if let Some(Color::Rgba(value)) = ValueParser::new(std::slice::from_ref(v)).color() =>
                    {
                        out.extend(parsed(|text| color(value, text)));
                    }
""",
        """\
                let own = match name.as_str() {
                    "rgb" | "rgba" | "hsl" | "hsla" | "hwb" => ValueParser::new(std::slice::from_ref(v)).color(),
                    _ => None,
                };
                match (name.as_str(), own) {
                    (name, _) if is_math(name) => out.push(math(name, args)),
                    (_, Some(Color::Rgba(value))) => out.extend(parsed(|text| color(value, text))),
""",
    ),
    (
        "lhtml-layout/src/flow/multicol.rs",
        """\
            Fragment::Box(b) if let Some(k) = chunks(b, limit) => {
""",
        """\
            Fragment::Box(b) if chunks(b, limit).is_some() => {
                let k = chunks(b, limit).unwrap_or(1);
""",
    ),
]
# the number of a decision at the end of a description
DECISION = re.compile(r" \([A-Z]\d+\)$")

CRATES = Path(__file__).resolve().parent.parent / "crates"
COMMENTS = Path(__file__).resolve().with_name("renderer_comments.json")


class Unknown(Exception):
    """A source that this script does not know how to copy."""


# ---- the repositories


class Repository:
    """The files of one revision, as they are stored: no line ends are changed."""

    def __init__(self, folder, revision):
        self.git = ["git", "-C", str(folder)]
        self.revision = revision
        self.names = self.run("ls-tree", "-r", "-z", "--name-only", revision).decode().split("\0")[:-1]

    def run(self, *arguments):
        done = subprocess.run([*self.git, *arguments], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if done.returncode:
            raise Unknown(done.stderr.decode(errors="replace").strip())
        return done.stdout

    def read(self, name):
        return self.run("cat-file", "blob", f"{self.revision}:{name}")

    def text(self, name):
        return self.read(name).decode("utf-8")


# ---- Rust without its tests

ENDS_AT_BRACE = re.compile(r"(pub(\([a-z ]+\))? |unsafe |const (?=fn))*(mod|fn|impl|struct|enum|trait)\b|thread_local!")
ENDS_AT_SEMICOLON = re.compile(r"(pub(\([a-z ]+\))? )?(use|type|const|static|let)\b|[A-Za-z_][\w:]*(\.|\()")
CFG = re.compile(r"#\[cfg\((.*)\)\]")
MODULE = re.compile(r"^\s*(?:pub(?:\([a-z ]+\))? )?mod (\w+);", re.M)


def blank(code):
    """The same text with every comment, string and character blanked out: the places stay the same."""
    out, at = [], 0
    for _, start, end in spans(code):
        out += [code[at:start], re.sub(r"[^\n]", " ", code[start:end])]
        at = end
    return "".join(out) + code[at:]


def item_end(code, at, where):
    """The end of the item or statement that begins at `at`, in blanked code."""
    head = code[at:]
    braces = bool(ENDS_AT_BRACE.match(head))
    if not braces and not ENDS_AT_SEMICOLON.match(head):
        raise Unknown(f"{where}: no rule for the end of {head.splitlines()[0]!r}")
    depth = 0
    for i in range(at, len(code)):
        c = code[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
            if depth < 0:
                break
            if depth == 0 and c == "}" and braces:
                return i + 1
        elif c == ";" and depth == 0:
            return i + 1
    raise Unknown(f"{where}: {head.splitlines()[0]!r} has no end")


def without_tests(text, name):
    """A Rust file without what is there for tests alone."""
    lines = text.split("\n")
    code = blank(text)
    plain = code.split("\n")
    offsets = [0]
    for line in lines:
        offsets.append(offsets[-1] + len(line) + 1)
    out, i = [], 0
    while i < len(lines):
        attribute = CFG.fullmatch(plain[i].strip())
        condition = attribute[1] if attribute else "test" if plain[i].strip() == "#[test]" else ""
        if not re.search(r"\btest\b", condition):
            if re.search(r"\bcfg(_attr|!)?\b.*\btest\b", plain[i]):
                raise Unknown(f"{name}:{i + 1}: no rule for {lines[i].strip()!r}")
            out.append(lines[i])
            i += 1
            continue
        if condition == "not(test)":
            i += 1
            continue
        if condition != "test" and not condition.startswith("all(test, "):
            raise Unknown(f"{name}:{i + 1}: no rule for {lines[i].strip()!r}")
        # what is written about it goes as well
        while out and re.match(r"\s*(//(?!!)|#\[)", out[-1]):
            out.pop()
        i += 1
        while plain[i].strip().startswith("#[") or not plain[i].strip():
            i += 1
        start = offsets[i] + len(lines[i]) - len(lines[i].lstrip())
        end = item_end(code, start, f"{name}:{i + 1}")
        while offsets[i + 1] < end:
            i += 1
        if plain[i][end - offsets[i] :].strip():
            raise Unknown(f"{name}:{i + 1}: more code after the end of a test")
        i += 1
        before = out[-1].strip() if out else "{"
        while i < len(lines) and not lines[i].strip() and (not before or before.endswith("{")):
            i += 1
        while out and not out[-1].strip() and (i >= len(lines) or lines[i].strip().startswith("}")):
            out.pop()
        # as rustfmt writes it: nothing between the braces, or a closure of one expression without them
        if out and out[-1].endswith("{") and lines[i].strip() == "}":
            out[-1] += "}"
            i += 1
        elif out and out[-1].endswith("| {") and lines[i + 1].strip().startswith("}"):
            out[-1] = out[-1][:-1] + lines[i].strip() + lines[i + 1].strip()[1:]
            i += 2
    return "\n".join(out).rstrip("\n") + "\n"


def sources(repository, folder):
    """The sources of a crate: the modules from lib.rs on, and the data beside them."""
    files, open_modules = {}, ["src/lib.rs"]
    while open_modules:
        name = open_modules.pop()
        text = without_tests(repository.text(f"{folder}/{name}"), f"{folder}/{name}")
        files[name] = text.encode()
        code = blank(text)
        if re.search(r"#\[path\b", code):
            raise Unknown(f"{folder}/{name}: no rule for a module with a path of its own")
        at = PurePosixPath(name)
        below = at.parent if at.stem in ("lib", "mod") else at.with_suffix("")
        for module in MODULE.findall(code):
            both = [f"{below}/{module}.rs", f"{below}/{module}/mod.rs"]
            open_modules += [m for m in both if f"{folder}/{m}" in repository.names]
    for name in repository.names:
        if name.startswith(f"{folder}/src/") and not name.endswith(".rs"):
            files[name.removeprefix(f"{folder}/")] = repository.read(name)
    return files


# ---- manifests


def value(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, str):
        return '"' + v.replace("\\", "\\\\").replace('"', '\\"') + '"'
    if isinstance(v, list):
        return "[" + ", ".join(map(value, v)) + "]"
    if isinstance(v, dict):
        return "{ " + ", ".join(f"{k} = {value(x)}" for k, x in v.items()) + " }"
    raise Unknown(f"no rule for {v!r} in a manifest")


def dependency(name, own, shared):
    """A dependency with what its workspace says about it. A crate of ours is the one beside it."""
    own = {"version": own} if isinstance(own, str) else dict(own)
    if own.pop("workspace", False):
        base = shared[name]
        base = {"version": base} if isinstance(base, str) else dict(base)
        features = base.pop("features", []) + own.pop("features", [])
        own = {**base, **own, **({"features": features} if features else {})}
    if "path" in own or "git" in own:
        for key in ("path", "git", "rev", "version"):
            own.pop(key, None)
        own = {"path": f"../{name}", **own}
    return own["version"] if list(own) == ["version"] else own


def manifest(repository, folder, revision):
    """A crate's manifest without its workspace: every value it shares there is written out."""
    data = tomllib.loads(repository.text(f"{folder}/Cargo.toml"))
    workspace = tomllib.loads(repository.text("Cargo.toml"))["workspace"]
    package = data.pop("package")
    lines = [f"# copied by tools/copy_renderer.py from revision {revision}", "[package]"]
    for key, own in package.items():
        if key == "repository":
            lines.append("repository.workspace = true")
            continue
        if isinstance(own, dict) and own.pop("workspace", False):
            own = workspace["package"][key]
        if key == "license":
            if own not in LICENCES:
                raise Unknown(f"{folder}/Cargo.toml: no rule for the licence {own!r}")
            lines.append("license.workspace = true")
            continue
        if key == "description":
            own = DECISION.sub("", with_our_name(own))
        lines.append(f"{key} = {value(own)}")

    def table(title, dependencies):
        lines.extend(["", f"[{title}]"])
        for name, own in dependencies.items():
            lines.append(f"{name} = {value(dependency(name, own, workspace['dependencies']))}")

    if features := data.pop("features", None):
        lines += ["", "[features]", *(f"{k} = {value(v)}" for k, v in features.items())]
    table("dependencies", data.pop("dependencies"))
    data.pop("dev-dependencies", None)
    for system, tables in data.pop("target", {}).items():
        tables.pop("dev-dependencies", None)
        if own := tables.pop("dependencies", None):
            table(f"target.'{system}'.dependencies", own)
        if tables:
            raise Unknown(f"{folder}/Cargo.toml: no rule for {sorted(tables)}")
    if data:
        raise Unknown(f"{folder}/Cargo.toml: no rule for {sorted(data)}")
    return ("\n".join(lines) + "\n").encode()


# ---- the copy


def with_our_licence(text, name):
    """A file with parts of the WHATWG, whose comment names the licence and the notice as they are here."""
    found = [(old, new) for old, new in SAID if text.count(old) == 1]
    if len(found) != 1:
        raise Unknown(f"{name}: it does not say once where the notice of the WHATWG is")
    return text.replace(*found[0])


def with_our_name(text):
    for theirs, ours in OWN_NAME:
        text = theirs.sub(ours, text)
    return text


def for_older_rust(text, theirs, ours, name):
    if text.count(theirs) != 1:
        raise Unknown(f"{name}: what is written for an older Rust is not there once")
    return text.replace(theirs, ours)


def mark(lines):
    """What tells the comment that was replaced: its text is not repeated here."""
    return hashlib.sha256("\n".join(lines).encode()).hexdigest()[:16]


def with_our_comments(text, changes, name):
    """A file with the comments that are written anew here. `changes` go from its first line to its last."""
    lines = text.split("\n")
    for change in reversed(changes):
        start = change["line"] - 1
        end = start + change["lines"]
        if mark(lines[start:end]) != change["was"]:
            raise Unknown(f"{name}:{change['line']}: not the comment that {COMMENTS.name} replaces")
        lines[start:end] = change["now"]
    new = "\n".join(lines)
    if program(new) != program(text):
        raise Unknown(f"{name}: {COMMENTS.name} changes more than comments")
    return new


def changed_comments(theirs, ours, name):
    """The changes that make the file `theirs` into `ours`."""
    if program(theirs) != program(ours):
        raise Unknown(f"{name}: it differs in more than its comments")
    old, new = theirs.split("\n"), ours.split("\n")
    return [
        {"line": a + 1, "lines": b - a, "was": mark(old[a:b]), "now": new[c:d]}
        for what, a, b, c, d in difflib.SequenceMatcher(None, old, new, autojunk=False).get_opcodes()
        if what != "equal"
    ]


def whatwg_notice(repository):
    blocks = re.findall(r"^```text\n(Copyright © WHATWG .*?)^```$", repository.text("LICENSE.md"), re.M | re.S)
    if len(blocks) != 1:
        raise Unknown("LICENSE.md: the notice of the WHATWG is not there once")
    about = "The parts of this crate that come from the WHATWG's HTML Standard, named at the top of their files, are\n"
    return f"{about}under this notice:\n\n{blocks[0]}".encode()


def crate(repository, name, revision):
    folder = f"crates/{name}"
    files = {"Cargo.toml": manifest(repository, folder, revision)}
    files |= sources(repository, folder)
    if name in WHATWG:
        files[NOTICE] = whatwg_notice(repository)
        for file in WHATWG[name]:
            files[file] = with_our_licence(files[file].decode(), f"{folder}/{file}").encode()
    if left := [f for f, text in files.items() if f.endswith((".rs", ".toml")) and b"0BSD" in text]:
        raise Unknown(f"{folder}: {left} name the licence of the other repository")
    # rustfmt reads the nearest one: the copy stays formatted as it was written
    if "rustfmt.toml" in repository.names:
        files["rustfmt.toml"] = repository.read("rustfmt.toml")
    return files


def copies(renderer, backgrounds, comments):
    page = Repository(renderer, RENDERER)
    demos = Repository(backgrounds, BACKGROUNDS)
    both = {f"lhtml-{name}": crate(page, f"lhtml-{name}", RENDERER) for name in PAGE}
    both["xiu-demos"] = crate(demos, "xiu-demos", BACKGROUNDS)
    for name, files in both.items():
        for file in files:
            if file.endswith(".rs"):
                files[file] = with_our_name(files[file].decode()).encode()
    for place, theirs, ours in OLDER_RUST:
        name, _, file = place.partition("/")
        both[name][file] = for_older_rust(both[name][file].decode(), theirs, ours, place).encode()
    for place, changes in comments.items():
        name, _, file = place.partition("/")
        if file not in both.get(name, {}):
            raise Unknown(f"{COMMENTS.name}: {place} is not in the revision")
        both[name][file] = with_our_comments(both[name][file].decode(), changes, place).encode()
    return both


def write_comments(wanted):
    """Writes renderer_comments.json from the crates as they are here. `wanted` is the copy without it."""
    found = {}
    for name, files in wanted.items():
        for file, theirs in files.items():
            here = CRATES / name / file
            if file.endswith((".rs", ".wgsl")) and here.is_file() and not same(here.read_bytes(), theirs):
                ours = here.read_bytes().decode().replace("\r\n", "\n")
                found[f"{name}/{file}"] = changed_comments(theirs.decode(), ours, f"{name}/{file}")
    text = json.dumps(dict(sorted(found.items())), indent=1, ensure_ascii=False)
    COMMENTS.write_bytes(f"{text}\n".encode())
    return sum(map(len, found.values()))


def present(folder):
    return {f.relative_to(folder).as_posix(): f for f in folder.rglob("*") if f.is_file()} if folder.is_dir() else {}


def same(kept, wanted):
    # a checkout may have the line ends of its system; a file with a zero byte is no text
    return kept == wanted or (b"\0" not in wanted and kept.replace(b"\r\n", b"\n") == wanted.replace(b"\r\n", b"\n"))


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="write nothing; end with 1 if a crate differs")
    mode.add_argument("--comments", action="store_true", help="only write renderer_comments.json, from the crates here")
    parser.add_argument("renderer", type=Path, help="a clone of the page renderer")
    parser.add_argument("backgrounds", type=Path, help="a clone of the moving backgrounds")
    given = parser.parse_args()
    try:
        if given.comments:
            print(f"{write_comments(copies(given.renderer, given.backgrounds, {}))} comments written anew here")
            return 0
        wanted = copies(given.renderer, given.backgrounds, json.loads(COMMENTS.read_text("utf-8")))
    except Unknown as error:
        print(f"copy_renderer: {error}", file=sys.stderr)
        return 2
    differ = 0
    for name, files in wanted.items():
        folder = CRATES / name
        here = present(folder)
        for file in sorted(files.keys() | here.keys()):
            if file not in files:
                what = "is not in the revision"
            elif file not in here:
                what = "is missing"
            elif not same(here[file].read_bytes(), files[file]):
                what = "differs"
            else:
                continue
            differ += 1
            if given.check:
                print(f"crates/{name}/{file} {what}")
            elif file in files:
                target = folder / file
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(files[file])
            else:
                here[file].unlink()
    if given.check:
        print("the copy differs" if differ else "the copy is the revision's")
        return 1 if differ else 0
    print(f"{differ} files written or removed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
