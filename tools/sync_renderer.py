"""Brings the page renderer in crates/lhtml-* to the newest state of its own repository.

    python tools/sync_renderer.py --from RENDERER            copy it
    python tools/sync_renderer.py --from RENDERER --check    change nothing, say how far behind the copy is
    python tools/sync_renderer.py --from RENDERER --draft    copy it with those differences that still fit
    python tools/sync_renderer.py --from RENDERER --record   write down the comments that were changed here

RENDERER is a local clone of a repository that is not public. It is only read, at its branch `main`. The commit that
the copy comes from is written into crates/RENDERER.txt.

A copy has a crate's manifest and its sources. The tests stay in the repository they come from: the `tests` and
`fixtures` folders, what is under `#[cfg(test)]` or `#[test]`, and the dependencies that only tests use. Data beside the
sources is copied only if DATA below names it.

What is different here on purpose is in copied_differences.json, beside this script:

- "names": names that say something only there, as a pattern, and what stands here,
- "program": places that are written in another way here, with the reason,
- "comments": comments that speak of plans and programs that are not here, and what stands in their place. Of the old
  comment there is only a fingerprint.

The marks that remove_marks.py takes out by itself need no entry. When a difference has no place any more, or when
check_public_tree.py would refuse a file, nothing is written and each such place is listed. Then --draft writes the crates
all the same; change the comments in crates/, and --record writes them down, and lists those of ours that are
not there any more. It refuses a change of anything but a comment: that belongs into "program", by hand.

The renderer is Xiu's authors' own work, under the 0BSD licence there. Here the copy is under the licence of this
repository, as every crate, and the manifests and comments say so. Two crates hold parts of the WHATWG's HTML standard.
They keep its notice, in the file LICENSE-WHATWG.
"""

import argparse
import difflib
import hashlib
import json
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path, PurePosixPath

import check_public_tree
from comments import program, spans
from remove_marks import cleaned

BRANCH = "main"
PAGE = ["css", "display-list", "dom", "engine", "image", "layout", "paint", "parse", "resource", "text"]
# data beside the sources that belongs into the program; all of it has its licence beside it
DATA = {"lhtml-layout/src/box_tree/hyph-en-us.hyb", "lhtml-layout/src/box_tree/hyph-en-us.LICENSE"}
# these two hold text of the WHATWG's HTML standard, and their sources say where its notice is
WHATWG = {
    "lhtml-css": ["src/ua.rs"],
    "lhtml-parse": ["src/entities.rs", "src/entities/named.rs", "src/quirks.rs"],
}
NOTICE = "LICENSE-WHATWG"
# what the crates take from the top folder there: versions, the notice of the WHATWG and the format
SHARED = ["Cargo.toml", "LICENSE.md", "rustfmt.toml"]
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
# the number of a decision at the end of a description
DECISION = re.compile(r" \([A-Z]\d+\)$")

ROOT = Path(__file__).resolve().parent.parent
CRATES = ROOT / "crates"
DIFFERENCES = Path(__file__).resolve().with_name("copied_differences.json")
REVISION = "RENDERER.txt"


class Unknown(Exception):
    """Something that this script does not know how to copy: one line for each."""


# ---- the repositories


class Repository:
    """The files of one revision, as they are stored: no line ends are changed."""

    def __init__(self, folder, revision):
        self.git = ["git", "-C", str(folder)]
        self.revision = self.run("rev-parse", "--verify", f"{revision}^{{commit}}").decode().strip()
        self.names = self.run("ls-tree", "-r", "-z", "--name-only", self.revision).decode().split("\0")[:-1]

    def run(self, *arguments):
        done = subprocess.run([*self.git, *arguments], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if done.returncode:
            raise Unknown(done.stderr.decode(errors="replace").strip())
        return done.stdout

    def read(self, name):
        return self.run("cat-file", "blob", f"{self.revision}:{name}")

    def text(self, name):
        return self.read(name).decode("utf-8")

    def commits_since(self, revision, folders=()):
        return int(self.run("rev-list", "--count", f"{revision}..{self.revision}", "--", *folders))


# ---- Rust without its tests

ENDS_AT_BRACE = re.compile(r"(pub(\([a-z ]+\))? |unsafe |const (?=fn))*(mod|fn|impl|struct|enum|trait)\b|thread_local!")
ENDS_AT_SEMICOLON = re.compile(r"(pub(\([a-z ]+\))? )?(use|type|const|static|let)\b|[A-Za-z_][\w:]*(\.|\()")
# a field of a struct, where it is declared and where it gets its value: its comma ends a line
FIELD = re.compile(r"(pub(\([a-z ]+\))? )?[a-z_]\w*: ")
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
    field = not braces and bool(FIELD.match(head))
    if not field and not braces and not ENDS_AT_SEMICOLON.match(head):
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
        elif c == "," and depth == 0 and field and code[i + 1 : i + 2] == "\n":
            if code.count("<", at, i) != code.count(">", at, i):
                break
            return i + 1
        elif c == ";" and depth == 0 and not field:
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
        if name.startswith(f"{folder}/src/") and not name.endswith((".rs", ".wgsl")):
            if name.removeprefix("crates/") not in DATA:
                raise Unknown(f"{name}: data that this script does not know: does it belong into the program?")
            files[name.removeprefix(f"{folder}/")] = repository.read(name)
        elif name.startswith(f"{folder}/src/") and name.endswith(".wgsl"):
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


def manifest(repository, folder, about, names):
    """A crate's manifest without its workspace: every value it shares there is written out."""
    data = tomllib.loads(repository.text(f"{folder}/Cargo.toml"))
    workspace = tomllib.loads(repository.text("Cargo.toml"))["workspace"]
    package = data.pop("package")
    lines = [f"# {about}", "[package]"]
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
            own = DECISION.sub("", with_our_name(own, names))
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


# ---- what is different here


def read_differences():
    return json.loads(DIFFERENCES.read_text("utf-8"))


def write_differences(differences):
    """One line for each difference, so that a change of one is a change of one line."""

    def rows(entries):
        return ",\n".join(f"  {json.dumps(e, ensure_ascii=False)}" for e in entries)

    comments = ",\n".join(
        f"  {json.dumps(name)}: [\n{rows(entries)}\n  ]" for name, entries in sorted(differences["comments"].items())
    )
    text = f'{{\n "names": [\n{rows(differences["names"])}\n ],\n "program": [\n{rows(differences["program"])}\n ],\n'
    DIFFERENCES.write_bytes(f'{text} "comments": {{\n{comments}\n }}\n}}\n'.encode())


def with_our_licence(text, name):
    """A file with parts of the WHATWG, whose comment names the licence and the notice as they are here."""
    found = [(old, new) for old, new in SAID if text.count(old) == 1]
    if len(found) != 1:
        raise Unknown(f"{name}: it does not say once where the notice of the WHATWG is")
    return text.replace(*found[0])


def with_our_name(text, names):
    for name in names:
        text = re.sub(name["was"], name["now"], text)
    return text


def with_our_program(text, change):
    """A file with one place written as it is here. It must stand there once."""
    theirs, ours = ("".join(f"{line}\n" for line in change[side]) for side in ("was", "now"))
    if text.count(theirs) != 1:
        raise Unknown(f"{change['file']}: what is written in another way here is not there once: {change['why']}")
    return text.replace(theirs, ours)


def mark(lines):
    """What tells the comment that was replaced: its text is not repeated here."""
    return hashlib.sha256("\n".join(lines).encode()).hexdigest()[:16]


def with_our_comments(text, changes, name, loose=False):
    """`(the file with the comments that are written anew here, what has no place in it)`"""
    lines, places, lost = text.split("\n"), [], []
    marks = {}
    for size in {c["lines"] for c in changes}:
        for at in range(len(lines) - size + 1):
            marks.setdefault((size, mark(lines[at : at + size])), []).append(at)
    for change in changes:
        found = marks.get((change["lines"], change["was"]), [])
        if len(found) == 1:
            places.append((found[0], change))
        else:
            said = " ".join(change["now"]).strip()[:70]
            lost.append(f"{name}: a comment is there {len(found)} times, not once; here it is: {said}")
    if lost and not loose:
        raise Unknown("\n".join(lost))
    places.sort(key=lambda p: p[0], reverse=True)
    below = len(lines)
    for at, change in places:
        if at + change["lines"] > below:
            raise Unknown(f"{name}:{at + 1}: two changes of one comment")
        below = at
        lines[at : at + change["lines"]] = change["now"]
    new = "\n".join(lines)
    if program(new) != program(text):
        raise Unknown(f"{name}: {DIFFERENCES.name} changes more than comments")
    return new, lost


def changed_comments(theirs, ours, name):
    """The changes that make the file `theirs` into `ours`. Each of them is found by what it replaces."""
    if program(theirs) != program(ours):
        raise Unknown(f"{name}: it differs in more than its comments")
    old, new = theirs.split("\n"), ours.split("\n")
    changes, last = [], 0
    for what, a, b, c, d in difflib.SequenceMatcher(None, old, new, autojunk=False).get_opcodes():
        if what == "equal":
            continue
        # a comment that stands there twice, or none at all, is told by the lines before it
        while a > last and (a == b or sum(old[i : i + b - a] == old[a:b] for i in range(len(old))) > 1):
            a, c = a - 1, c - 1
        changes.append({"lines": b - a, "was": mark(old[a:b]), "now": new[c:d]})
        last = b
    if with_our_comments(theirs, changes, name)[0] != ours:
        raise Unknown(f"{name}: its comments cannot be written down")
    return changes


# ---- the copy


def whatwg_notice(repository):
    blocks = re.findall(r"^```text\n(Copyright © WHATWG .*?)^```$", repository.text("LICENSE.md"), re.M | re.S)
    if len(blocks) != 1:
        raise Unknown("LICENSE.md: the notice of the WHATWG is not there once")
    about = "The parts of this crate that come from the WHATWG's HTML Standard, named at the top of their files, are\n"
    return f"{about}under this notice:\n\n{blocks[0]}".encode()


def crate(repository, name, about, differences, clean=cleaned):
    """The files of one crate, with all that is different here but the comments. `clean` takes out marks."""
    folder = f"crates/{name}"
    files = {"Cargo.toml": manifest(repository, folder, about, differences["names"])}
    files |= sources(repository, folder)
    if name in WHATWG:
        files[NOTICE] = whatwg_notice(repository)
        for file in WHATWG[name]:
            files[file] = with_our_licence(files[file].decode(), f"{folder}/{file}").encode()
    if left := [f for f, text in files.items() if f.endswith((".rs", ".toml")) and b"0BSD" in text]:
        raise Unknown(f"{folder}: {left} name the licence of the other repository")
    for file in files:
        if file.endswith((".rs", ".wgsl")):
            text = with_our_name(files[file].decode(), differences["names"])
            for change in differences["program"]:
                if change["file"] == f"{name}/{file}":
                    text = with_our_program(text, change)
            files[file] = clean(file, text).encode()
    # rustfmt reads the nearest one: the copy stays formatted as it was written
    if "rustfmt.toml" in repository.names:
        files["rustfmt.toml"] = repository.read("rustfmt.toml")
    return {f"{name}/{file}": text for file, text in files.items()}


def with_differences(files, differences, crates, loose=False):
    """`(the files with our comments, the differences that have no place in them)`"""
    files, lost = dict(files), []
    for place, own in [("program", c["file"]) for c in differences["program"]] + [
        ("comments", f) for f in differences["comments"]
    ]:
        if own.split("/")[0] in crates and own not in files:
            lost.append(f"{own}: not in the revision, but in {DIFFERENCES.name} under {place}")
    for file, changes in differences["comments"].items():
        if file in files:
            try:
                text, left = with_our_comments(files[file].decode(), changes, file, loose)
                files[file] = text.encode()
                lost += left
            except Unknown as error:
                lost.append(str(error))
    if lost and not loose:
        raise Unknown("\n".join(lost))
    return files, lost


def refused(files):
    """What check_public_tree.py would find in the files."""
    with tempfile.TemporaryDirectory(prefix="xiu-renderer-") as folder:
        root = Path(folder).resolve()
        for name in ("deny.toml", "Cargo.toml"):
            (root / name).write_bytes((ROOT / name).read_bytes())
        for name, data in files.items():
            path = root / "crates" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        found, _ = check_public_tree.finds(root)
    return [
        f"crates/{name.removeprefix('crates/')}:{line}: {kind}: {text}"
        for name, line, kind, text in found
        if name.startswith("crates/") and not (kind == "dead link" and (ROOT / text).exists())
    ]


def present(crates):
    """The files of the crates as they are here."""
    return {
        f.relative_to(CRATES).as_posix(): f
        for name in crates
        for f in sorted((CRATES / name).rglob("*"))
        if f.is_file()
    }


def same(kept, wanted):
    # a checkout may have the line ends of its system; a file with a zero byte is no text
    return kept == wanted or (b"\0" not in wanted and kept.replace(b"\r\n", b"\n") == wanted.replace(b"\r\n", b"\n"))


def differing(files, crates):
    """`(file, how it differs here from what a copy would give)`"""
    here = present(crates)
    for file in sorted(files.keys() | here.keys()):
        if file not in files:
            yield file, "is not in the revision"
        elif file not in here:
            yield file, "is missing"
        elif not same(here[file].read_bytes(), files[file]):
            yield file, "differs"


def write(files, crates):
    """Makes the crates here what `files` says, and gives the number of files that changed."""
    changed = list(differing(files, crates))
    for file, _ in changed:
        target = CRATES / file
        if file in files:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(files[file])
        else:
            target.unlink()
    return len(changed)


def record(files, differences, crates):
    """Writes down the comments of the crates as they are here. `files` is the copy without them.

    Gives their number, and those of ours that a draft replaced with a newer one of theirs and nobody wrote anew.
    """
    here = present(crates)
    comments = {f: c for f, c in differences["comments"].items() if f.split("/")[0] not in crates}
    for file, theirs in files.items():
        if file.endswith((".rs", ".wgsl")) and file in here and not same(here[file].read_bytes(), theirs):
            ours = here[file].read_bytes().decode().replace("\r\n", "\n")
            comments[file] = changed_comments(theirs.decode(), ours, file)
    write_differences({**differences, "comments": comments})
    gone = []
    for file, changes in differences["comments"].items():
        new = {c["was"] for c in comments.get(file, [])}
        text = here[file].read_bytes().decode().replace("\r\n", "\n") if file in here else ""
        for change in changes:
            ours = "\n".join(change["now"])
            if file.split("/")[0] in crates and change["was"] not in new and not (ours and ours in text):
                gone.append(f"{file}: this comment of ours is no longer kept:\n{ours}")
    return sum(len(c) for f, c in comments.items() if f.split("/")[0] in crates), gone


def copied_from():
    """The commit that the copy here comes from."""
    return re.search(r"\b[0-9a-f]{40}\b", (CRATES / REVISION).read_text("utf-8"))[0]


def renderer(repository, differences):
    about = f"copied by tools/sync_renderer.py; the revision is in crates/{REVISION}"
    files = {}
    for name in PAGE:
        files |= crate(repository, f"lhtml-{name}", about, differences)
    return files


def check(folder, differences, crates):
    """Says how far behind the copy is, and whether it was changed by hand."""
    old, new = Repository(folder, copied_from()), Repository(folder, BRANCH)
    own = [f"crates/{name}" for name in crates] + SHARED
    commits, ours = new.commits_since(old.revision), new.commits_since(old.revision, own)
    print(f"copied from {old.revision[:12]}, {commits} commits behind; {ours} of them change what is copied")
    files, _ = with_differences(renderer(old, differences), differences, crates)
    by_hand = list(differing(files, crates))
    for file, how in by_hand:
        print(f"crates/{file} {how}")
    print(f"{len(by_hand)} files are not what the copy gives")
    return 1 if ours or by_hand else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--from", dest="folder", type=Path, required=True, help="a clone of the page renderer")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="write nothing; end with 1 if the copy is behind or changed")
    mode.add_argument("--draft", action="store_true", help="copy although some differences do not fit, and list them")
    mode.add_argument("--record", action="store_true", help="only write down the comments of the crates here")
    given = parser.parse_args()
    crates = [f"lhtml-{name}" for name in PAGE]
    differences = read_differences()
    try:
        if given.check:
            return check(given.folder, differences, crates)
        # what was changed here belongs to the commit that was copied, not to one that came since
        repository = Repository(given.folder, copied_from() if given.record else BRANCH)
        files = renderer(repository, differences)
        if given.record:
            count, gone = record(files, differences, crates)
            print("\n".join([f"{count} comments written down", *gone]))
            return 0
        files, lost = with_differences(files, differences, crates, given.draft)
        lost += refused(files)
        if lost and not given.draft:
            raise Unknown("\n".join(lost))
    except Unknown as error:
        print(f"sync_renderer: nothing is written\n{error}", file=sys.stderr)
        return 2
    for line in lost:
        print(line)
    changed = write(files, crates)
    (CRATES / REVISION).write_bytes(
        "The page renderer in crates/lhtml-* is a copy that tools/sync_renderer.py made of this commit of its own\n"
        f"repository, which is not public:\n\n{repository.revision}\n".encode()
    )
    print(f"{changed} files written or removed, {len(lost)} places left to change")
    return 1 if lost else 0


if __name__ == "__main__":
    sys.exit(main())
