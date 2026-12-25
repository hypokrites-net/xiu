"""Takes out of the texts what only the authors can follow: the marks of their planning.

    python tools/remove_marks.py          change the files here
    python tools/remove_marks.py --check  change nothing, list what is left

A mark is the number of a task or a decision, the section of a plan, the finding of a review, the day something was
done, a version from before the first public one, or who asked for what. None of them helps somebody who has only
this repository. A comment gives the reason itself.

Two kinds are taken out here: a pair of parentheses with nothing but marks in it, and a number with a colon at the
start of a comment. Only comments and pages are changed, never a program. Every other mark needs somebody who reads
the sentence, so it is listed. The exit status is 1 when one is left.
"""

import pathlib
import re
import subprocess
import sys

from comments import comments

ROOT = pathlib.Path(__file__).resolve().parent.parent
# texts of others, or made by a program
OTHERS = re.compile(r"Cargo\.lock|THIRD-PARTY-NOTICES\.md|crates/xiu-package/texts/.*")

TASK = r"T\d{2,4}[a-z]?"
DECISION = r"[DO]\d{1,3}(?:·T\d+)?"
SECTION = r"(?:[a-z']+ )?[Dd]esign §\d[\d.]*(?:(?:,| and| to) §\d[\d.]*)*"
FINDING = r"(?:[Tt]he )?[Rr]eview(?:'s)? [A-Za-z]{1,2}\d{1,3}"
DAY = r"20(?:2[5-9]|[3-9]\d)-\d\d(?:-\d\d)?"
VERSION = r"0\.2[0-3]\.\d{1,2}"
ONE = rf"(?:{TASK}|{DECISION}|{SECTION}|{FINDING}|{DAY}|(?:since )?{VERSION})"

# in comments and pages: what it looks like, and what stands there afterwards
RULES = [
    # the space before it goes as well, or the line break if it stood at the start of a line
    (re.compile(rf" ?\({ONE}(?:[,;] {ONE})*\)"), ""),
    (re.compile(rf"(?m)^([ \t]*(?://[/!]?|\#) )(?:{TASK}|{FINDING}): (\w)"), lambda m: m[1] + m[2].upper()),
]


def words(pattern):
    """A pattern with `~` where words are apart: by a space, or by the line's end and the next comment's start."""
    return re.compile(pattern.replace("~", r"(?: |[ ]?\n[ \t]*(?://[/!]?|\#)?[ ]*)"))


# kind, whether it is looked for in programs too, what it looks like
MARKS = [
    ("task number", True, re.compile(rf"\b{TASK}\b|\bt\d{{3,4}}(?=_)|(?<=_)t\d{{3,4}}\b")),
    ("decision number", False, re.compile(rf"\b(?:{DECISION}|[DR]\d{{1,2}}[a-z])\b")),
    (
        "section of a plan",
        False,
        # a section of a standard has the name of the standard before it
        words(
            r"\b[Dd]esigns?(?:'s?)?(?:~|-)(?:§|Q?\d)|(?<!\w )§\d|\b\d\.\d-[A-Z]{3,}\b|\b[Pp]lanning~(?:logs?|repo\w*)\b"
        ),
    ),
    (
        "finding of a review",
        False,
        words(
            r"\b[Rr]eview(?:'s)?~[A-Za-z]{1,2}\d{1,3}\b|\b[Tt]he~verify\b|\b(?:[Pp]ick|[Qq]uestion|[Aa]nswer)~\d"
            r"|\b[Vv]erify~r\d|\b[A-Z]{4,}-\d{1,2}:|\b[a-z]{2}\d(?:-[a-z]+)+-\d+\b|[(,]~?[BMmnp]\d{1,2}[a-z]?\)"
            r"|(?m:^[ \t]*(?://[/!]?|\#) [BMPRmnp]\d{1,3}(?: \([^)]*\))?: )"
        ),
    ),
    ("day of the work", False, words(rf"\b{DAY}\b|\b(?:last|this|next)~(?:week|month)\b")),
    (
        "version before the first public one",
        False,
        # a version of something else has its name before it
        re.compile(rf"\b{VERSION}\b|(?<![\w.] )(?<![\w.`\"-])0\.\d{{1,2}}\.\d{{1,2}}(?![\w.]*\d)|\b0\.\d\.\d+'s\b"),
    ),
    (
        "who asked for it",
        False,
        words(
            r"\b(?:[Uu]ser|[Oo]wner)(?:'s~(?:pick|ask|wish|request|decision)|~decision|, 20\d\d)"
            r"|\b[Aa]s~the~(?:user|owner)~asked\b|\((?:the~)?(?:user|owner)\)|\b[Yy]our~(?:rules|pick|wish|decision)\b"
        ),
    ),
]
# where a find is right: kind, file, find
ALLOWED = [
    # a value of a formula; the white point of a colour space
    ("decision number", r"crates/xiu-demos/src/light\.rs", r"D0"),
    ("decision number", r"crates/lhtml-css/src/.*", r"D50"),
    # sections of the standards of HTML and CSS
    ("section of a plan", r"crates/lhtml-.*", r"§\d"),
]


def tracked(root):
    """The names of the files: git's, or in a copy without git all but what is made there."""
    listed = subprocess.run(["git", "ls-files", "-z", "-co", "--exclude-standard"], cwd=root, capture_output=True)
    if (root / ".git").exists() and listed.returncode == 0:
        names = listed.stdout.decode().split("\0")[:-1]
    else:
        names = [p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file() or p.is_symlink()]
        names = [n for n in names if not n.startswith("target/") and "__pycache__/" not in n]
    return sorted(n for n in set(names) if (root / n).is_file() or (root / n).is_symlink())


def text_of(path):
    """The text of a file with the line ends of Unix, or nothing if it is no text."""
    data = path.read_bytes()
    if b"\0" in data:
        return None
    try:
        return data.decode().replace("\r\n", "\n")
    except UnicodeDecodeError:
        return None


def cleaned(name, text):
    out, at = [], 0
    for start, end in comments(name, text):
        part = text[start:end]
        for old, new in RULES:
            part = old.sub(new, part)
        out += [text[at:start], part]
        at = end
    return "".join(out) + text[at:]


def marks(name, text):
    """`(line, kind, find)` of each mark in a file; line 0 is its name."""
    if OTHERS.fullmatch(name):
        return []
    found = []
    where = []
    for start, end in comments(name, text):
        # comments on lines that follow each other are read as one: a sentence goes on there
        if where and where[-1][1] + 1 == start:
            start = where.pop()[0]
        where.append((start, end))
    for kind, everywhere, pattern in MARKS:
        found += [(0, kind, m[0]) for m in pattern.finditer(name) if everywhere]
        places = [(0, len(text))] if everywhere else where
        for start, end in places:
            for m in pattern.finditer(text, start, end):
                if not any(kind == k and re.fullmatch(f, name) and re.fullmatch(t, m[0]) for k, f, t in ALLOWED):
                    found.append((text.count("\n", 0, m.start()) + 1, kind, m[0].strip()))
    return sorted(found)


def main(root=ROOT, arguments=None):
    arguments = sys.argv[1:] if arguments is None else arguments
    if arguments not in ([], ["--check"]):
        print(__doc__, file=sys.stderr)
        return 2
    left = 0
    for name in tracked(root):
        path = root / name
        text = None if path.is_symlink() else text_of(path)
        if text is None:
            continue
        if not arguments and not OTHERS.fullmatch(name) and (new := cleaned(name, text)) != text:
            crlf = b"\r\n" in path.read_bytes()
            path.write_bytes((new.replace("\n", "\r\n") if crlf else new).encode())
            print(f"changed {name}")
            text = new
        for line, kind, find in marks(name, text):
            left += 1
            print(f"{name}:{line}: {kind}: {find}")
    print(f"{left} marks left")
    return 1 if left else 0


if __name__ == "__main__":
    sys.exit(main())
