"""Looks through the whole tree for what does not belong in a public repository.

    python tools/check_public_tree.py [--me] [TREE]

TREE is this repository, unless another folder is named: a checkout, or a copy of its files. Looked for are

- the marks that tools/remove_marks.py knows,
- names that mean nothing outside the authors' own work,
- home folders, mail addresses and private network addresses of real people and computers,
- keys, tokens and passwords,
- links and file names that lead nowhere,
- files that .gitignore should have held back, notes inside pictures, and large files,
- licences that deny.toml does not allow, and fonts.

With --me also your own names: those of your account, your home folder, this computer and your git. They are asked of
the system, and nothing here holds them.

Each find is a line `file:line: kind: text`, line 0 being the file itself. The exit status is 1 if there is any.
"""

import getpass
import hashlib
import pathlib
import re
import socket
import struct
import subprocess
import sys
import tomllib
import urllib.parse

from comments import comments
from remove_marks import OTHERS, ROOT, marks, text_of, tracked

# Names that stay out, as the start of the SHA-256 of their small letters, so that this list does not say them.
NAMES = """
03e45d11529b696e 0d6db7feb74f3949 3b4efb8c1ae1ed3d 3ea125d0bff386e6 40b1e53ae33eba58 57de4cf40144bdf7
5d72436256ada538 60965168ce762e94 6411fa34eaba41f6 67f2d22514622d1b 68ff51b5061f30c1 72c2a0cb14854fa4
751a16d8cb41ea83 795c2dfa302dbfca 7d3194f79e645c42 7f871cbf905f6e0c ac0a3dfd6dddb209 add92b9cde2bdbf3
b3e21da131b34561 b487add35e3464cf bad7b216aea80096 c436e072e6ad8e07 c70eca6b0f88f44d c857d09db23e6822
d1a39d3cb25a9a7c dfd63557b46a1c5e eaa4ebcd39393089 ec1d076d112b9b44 f7bed5a9de858cf4
""".split()
# as many letters, digits, and signs inside, as a name may have
WORD = re.compile(r"[a-z0-9]+(?:[-_][a-z0-9]+)*")

# kind, what it looks like
TEXTS = [
    (
        "home folder",
        re.compile(r"(?:[A-Za-z]:|/mnt/[a-z])[/\\]+Users[/\\]+(?!\.)[^/\\\s\"'`<>|:,;)]+|(?<![\w.])/(?:home|Users)/[\w.-]+", re.I),
    ),
    ("mail address", re.compile(r"[\w.+-]+@(?:[\w-]+\.)+(?!(?:png|service)\b)[A-Za-z]{2,}\b")),
    (
        "private network address",
        re.compile(r"(?<![\d.])(?:10\.\d{1,3}|192\.168|172\.(?:1[6-9]|2\d|3[01]))\.\d{1,3}\.\d{1,3}(?![\d.])"),
    ),
    (
        "secret",
        re.compile(
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----|\bgh[pousr]_\w{30,}|\bgithub_pat_\w{20,}|\bglpat-[\w-]{20,}|\bAKIA[0-9A-Z]{16}\b"
            r"|\bsk-[\w-]{20,}|\bxox[abprs]-[\w-]{10,}|\bAIza[\w-]{35}|\beyJ[\w-]{10,}\.eyJ[\w-]{10,}"
            r"|\b(?i:password|passwd|secret|token|api_?key)[\"']?\s*[:=]\s*[\"'][^\"'\s]{8,}[\"']"
        ),
    ),
]
# hashes of commits, looked for in comments and pages: nobody can look up those of another repository
COMMIT = re.compile(r"(?<![\w#-])(?=[0-9a-f]*[a-f])(?=[0-9a-f]*\d)(?:[0-9a-f]{40}|[0-9a-f]{7,12})(?![\w-])")

# where a find is right: kind, file, find
ALLOWED = [
    # homes of nobody in tests and examples
    ("home folder", r".*", r".*[/\\](?:me|you|u|x|x\.lnk|test\.txt|someone|Zoë)"),
    ("mail address", r".*", r".*@(?:example\.(?:org|com|net)|[\w.-]+\.(?:test|invalid|example))"),
    ("private network address", r"crates/xiu-core/src/session_url/tests\.rs", r"192\.168\.1\.1|10\.0\.0\.1"),
    # the revisions that the copied crates come from
    ("commit", r"crates/(?:lhtml-[a-z-]+|xiu-demos)/Cargo\.toml", r"[0-9a-f]{40}"),
    # a name in hexadecimal
    ("commit", r"docs/CAPABILITIES\.md", r"636f6c6f7273"),
    # the texts that are looked for
    ("licence", r"tools/check_public_tree\.py", r".*"),
]

# files over the limit, and why
LIMIT = 256 * 1024
LARGE = {
    "THIRD-PARTY-NOTICES.md": "the licence text of every library",
    "crates/lhtml-css/src/properties.rs": "every property of CSS in one list",
}
LEFTOVER = re.compile(
    r"(?:.*/)?(?:target|__pycache__|node_modules|xiu-trial|\.(?!github/)[\w-]+)/.*"
    r"|(?:.*/)?(?:\.env(?:\..*)?|\.DS_Store|Thumbs\.db|desktop\.ini|id_(?:rsa|ed25519).*)"
    r"|.*(?:\.(?:log|exe|dll|pdb|so|o|obj|a|lib|rlib|pyc|swp|tmp|bak|orig|rej|patch|pem|key|pfx|p12|zip|7z|gz)|~)",
    re.I,
)
FONT = re.compile(r".*\.(?:ttf|ttc|otf|otc|woff2?|eot|pfb|bdf|pcf)", re.I)
# the beginnings of licence texts that ask for more than their notice
STRICT = re.compile(
    r"GNU (?:LESSER |LIBRARY |AFFERO )?GENERAL PUBLIC LICENSE|Mozilla Public License,? [Vv]ersion|SIL OPEN FONT LICENSE"
    r"|Creative Commons Attribution|Eclipse Public License -",
)
SPDX = re.compile(r"(?m)SPDX-License-Identifier: *([^\n*]+?) *(?:-->)?$")

LINK = re.compile(r"!?\[[^\]\n]*\]\(\s*<?([^)\s>]+)>?[^)\n]*\)|^\s*\[[^\]\n]+\]:\s*<?([^\s>]+)")
# a file of this repository that a comment or a page names
NAMED = re.compile(r"(?<![\w/.:-])((?:docs|tools|crates|shell|packaging|\.github)/[\w./-]*\.\w+)(?![\w*{/])")


def digest(word):
    return hashlib.sha256(word.encode()).hexdigest()[:16]


def my_names():
    """The names of whoever runs this, without those that many computers have."""
    found = {getpass.getuser(), pathlib.Path.home().name, socket.gethostname()}
    for key in ("user.name", "user.email"):
        said = subprocess.run(["git", "config", key], capture_output=True, text=True).stdout.strip()
        found |= {said, *re.split(r"[@+]", said)[:-1]}
    common = {"root", "user", "admin", "administrator", "runner", "runneradmin", "ubuntu", "localhost", "home", "test"}
    return {n.lower() for n in found if len(n) > 3 and n.lower() not in common}


def allowed(kind, name, found):
    return any(kind == k and re.fullmatch(file, name) and re.fullmatch(what, found, re.S) for k, file, what in ALLOWED)


def anchors(text):
    """The names GitHub gives to the headings of a page."""
    seen, out, fenced = {}, set(), False
    for line in text.split("\n"):
        if line.lstrip().startswith("```"):
            fenced = not fenced
        heading = None if fenced else re.match(r"#{1,6}\s+(.*?)\s*#*\s*$", line)
        if heading:
            words = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading[1])
            slug = re.sub(r"[^\w\- ]", "", words.lower()).replace(" ", "-")
            number = seen.get(slug, 0)
            seen[slug] = number + 1
            out.add(f"{slug}-{number}" if number else slug)
    return out


def dead_links(root, names, name, text):
    """`(line, target)` of each link of a page that leads nowhere in the tree."""
    path, fenced = root / name, False
    for number, line in enumerate(text.split("\n"), 1):
        if line.lstrip().startswith("```"):
            fenced = not fenced
        # what stands in backticks is an example, not a link
        for link in LINK.finditer("" if fenced else re.sub(r"`[^`]*`", "", line)):
            target = link[1] or link[2]
            if re.match(r"[a-z][a-z0-9+.-]*:", target, re.I):
                continue
            place, _, anchor = target.partition("#")
            goal = (path.parent / urllib.parse.unquote(place)).resolve() if place else path.resolve()
            inside = goal.is_relative_to(root.resolve()) and goal.relative_to(root.resolve()).as_posix()
            if not (inside in names or inside and any(n.startswith(f"{inside}/") for n in names)):
                yield number, target
            elif anchor and inside.endswith(".md") and anchor not in anchors(text_of(root / inside)):
                yield number, target


def picture_notes(data):
    """The notes inside a picture: who made it, when, and with what."""
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        at = 8
        while at + 8 <= len(data):
            size, kind = struct.unpack(">I4s", data[at : at + 8])
            if kind in (b"tEXt", b"zTXt", b"iTXt", b"eXIf", b"tIME"):
                yield kind.decode()
            at += size + 12
    elif data.startswith(b"\xff\xd8"):
        at = 2
        while at + 4 <= len(data) and data[at] == 0xFF and data[at + 1] != 0xDA:
            if data[at + 1] in (0xE1, 0xED, 0xFE):
                yield f"segment {data[at + 1]:02X}"
            at += 2 + struct.unpack(">H", data[at + 2 : at + 4])[0]


def licences(root, name, text, accepted):
    """`(line, licence)` of each licence in a file that is not one of the accepted."""
    said = [(text.count("\n", 0, m.start()) + 1, m[1].strip()) for m in SPDX.finditer(text)]
    if name.endswith("Cargo.toml"):
        manifest = tomllib.loads(text)
        for table in (manifest.get("package", {}), manifest.get("workspace", {}).get("package", {})):
            if isinstance(own := table.get("license"), str):
                said.append((0, own))
            elif table.get("name") and not own:
                said.append((0, "none named"))
    for line, licence in said:
        words = re.split(r" (?:AND|OR) |[()]", licence)
        if any(w.strip() and w.strip() not in accepted for w in words):
            yield line, licence
    for m in STRICT.finditer(text):
        yield text.count("\n", 0, m.start()) + 1, m[0]


def finds(root, mine=()):
    out = []
    names = tracked(root)
    everything = set(names)
    accepted = set(tomllib.loads(text_of(root / "deny.toml"))["licenses"]["allow"])
    hidden = subprocess.run(["git", "ls-files", "-z", "-ci", "--exclude-standard"], cwd=root, capture_output=True)
    held = set(hidden.stdout.decode().split("\0")) if (root / ".git").exists() else set()
    for name in names:
        path = root / name

        def add(line, kind, found):
            if not allowed(kind, name, found):
                out.append((name, line, kind, found))

        if path.is_symlink():
            add(0, "symbolic link", str(path.readlink()))
            continue
        data = path.read_bytes()
        if len(data) > LIMIT and name not in LARGE:
            add(0, "large file", f"{len(data)} bytes")
        if name in held or LEFTOVER.fullmatch(name):
            add(0, "file that is not to be kept", name)
        if FONT.fullmatch(name):
            add(0, "font", name)
        for note in picture_notes(data):
            add(0, "note in a picture", note)
        text = text_of(path)
        for line, kind, found in marks(name, text or ""):
            add(line, kind, found)
        # a file that is no text can hold words all the same
        words = data.decode("latin-1") if text is None else text
        for number, line in enumerate([name, *words.split("\n")]):
            small = line.lower()
            for word in WORD.findall(small):
                if any(digest(w) in NAMES for w in {word, *re.split("[-_]", word)}):
                    add(number, "private name", word)
            for word in mine:
                if re.search(rf"(?<![a-z0-9]){re.escape(word)}(?![a-z0-9])", small):
                    add(number, "your own name", word)
        if text is None or OTHERS.fullmatch(name):
            continue
        for kind, pattern in TEXTS:
            for m in pattern.finditer(text):
                add(text.count("\n", 0, m.start()) + 1, kind, m[0])
        for start, end in comments(name, text):
            for m in COMMIT.finditer(text, start, end):
                add(text.count("\n", 0, m.start()) + 1, "commit", m[0])
            for m in NAMED.finditer(text, start, end):
                # a crate names its own files from its own folder too
                crate = "/".join(name.split("/")[:2])
                if m[1] not in everything and f"{crate}/{m[1]}" not in everything:
                    add(text.count("\n", 0, m.start()) + 1, "dead link", m[1])
        if name.endswith(".md"):
            for number, target in dead_links(root, everything, name, text):
                add(number, "dead link", target)
        for number, licence in licences(root, name, text, accepted):
            add(number, "licence", licence)
    return sorted(set(out)), names


def main():
    arguments = sys.argv[1:]
    me = "--me" in arguments
    trees = [a for a in arguments if a != "--me"]
    if len(trees) > 1 or any(t.startswith("-") for t in trees):
        print(__doc__, file=sys.stderr)
        return 2
    root = pathlib.Path(trees[0]) if trees else ROOT
    if not (root / "deny.toml").is_file():
        print(f"check_public_tree: {root} is not a tree of Xiu: it has no deny.toml", file=sys.stderr)
        return 2
    found, names = finds(root, my_names() if me else ())
    for name, number, kind, text in found:
        print(f"{name}:{number}: {kind}: {text}")
    size = sum((root / n).lstat().st_size for n in names)
    print(f"{len(names)} files, {size} bytes, {len(found)} finds")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
