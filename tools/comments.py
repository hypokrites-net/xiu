"""Where the comments and strings of a file are, for the other tools here."""

import re

# Rust and WGSL: comments (block comments nest), strings, characters; a lifetime is not a character
SKIP = re.compile(
    r"""//[^\n]* | /\* | b?r(?P<hashes>\#*)" | [bc]?"(?:[^"\\]|\\.)*" | b?'(?:[^'\\\n]|\\[^\n][^'\n]*)'""",
    re.X | re.S,
)
# Python, TOML, YAML and shells: a comment starts at the beginning of a word
HASH = re.compile(r'''""".*?"""|"(?:[^"\\\n]|\\.)*"|'[^'\n]*'|(?:(?<=\s)|\A)\#[^\n]*''', re.S)

SLASHES = (".rs", ".wgsl")
MARKUP = re.compile(r"<!--.*?-->", re.S)

HASHES = (".py", ".toml", ".yml", ".desktop", ".zeta", ".gitignore", ".gitattributes")


def spans(code):
    """`(is a comment, start, end)` of each comment and string of a Rust or WGSL file."""
    at = 0
    while found := SKIP.search(code, at):
        start, end = found.span()
        # r"..." is a raw string only where no name goes on (`for"` does not occur in formatted code)
        if found["hashes"] is not None:
            close = '"' + found["hashes"]
            end = code.index(close, end) + len(close)
        elif found[0] == "/*":
            depth, end = 1, start + 2
            while depth:
                inner = re.compile(r"/\*|\*/").search(code, end)
                depth += 1 if inner[0] == "/*" else -1
                end = inner.end()
        yield found[0].startswith("/"), start, end
        at = end


def comments(name, text):
    """`(start, end)` of what is written for people in a file: its comments, or all of a page.

    A comment with a line of its own starts with that line.
    """
    if name.endswith(".md"):
        return [(0, len(text))]
    found = []
    if name.endswith(SLASHES):
        found = [(start, end) for comment, start, end in spans(text) if comment]
    elif name.endswith(HASHES):
        # a text in three quotes describes the module, class or function it stands in
        found = [m.span() for m in HASH.finditer(text) if m[0].startswith(("#", '"""'))]
    elif name.endswith((".html", ".svg")):
        found = [m.span() for m in MARKUP.finditer(text)]
    lines = [(text.rfind("\n", 0, start) + 1, start, end) for start, end in found]
    return [(start if text[line:start].strip() else line, end) for line, start, end in lines]


def program(code):
    """A Rust or WGSL file without its comments, and with one space where there is any."""
    out, at = [], 0
    for comment, start, end in spans(code):
        out += [re.sub(r"\s+", " ", code[at:start]), " " if comment else code[start:end]]
        at = end
    return re.sub(" +", " ", "".join(out) + re.sub(r"\s+", " ", code[at:])).strip()
