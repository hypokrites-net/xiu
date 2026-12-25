"""Tests of remove_marks.py, check_public_tree.py and the comments of copy_renderer.py.

    python -m unittest discover -s tools

What the tools look for is put together here from parts, so that this file has none of it.
"""

import io
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
import zlib
from contextlib import redirect_stderr, redirect_stdout
from unittest.mock import patch

TOOLS = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))

import check_public_tree  # noqa: E402
import copy_renderer  # noqa: E402
import remove_marks  # noqa: E402

TASK = "T" + "1234"
DAY = "2026" + "-11-02"
OLD = "0.2" + "2.7"
CLEAN = {
    "deny.toml": '[licenses]\nallow = ["MIT", "BSD-3-Clause"]\n',
    "Cargo.toml": '[workspace.package]\nlicense = "BSD-3-Clause"\n',
    ".gitignore": "/target/\n*.kept\n",
    "README.md": "# Xiu\n\nSee [the guide](docs/GUIDE.md#first-steps), `docs/GUIDE.md` and [the folder](docs).\n"
    "[The web](https://example.org/gone.md) is not looked at, `[a](b)` is code.\n",
    "docs/GUIDE.md": "# Guide\n\n## First steps\n\nWrite to me@example.org, not to user@1000.service.\n",
    "crates/xiu-one/Cargo.toml": '[package]\nname = "one"\nlicense.workspace = true\n',
    "crates/xiu-two/Cargo.toml": '[package]\nname = "two"\nlicense = "MIT OR (BSD-3-Clause AND MIT)"\n',
    "crates/xiu-one/src/lib.rs": "// CSS Text 3 §4.1 and docs/GUIDE.md, src/lib.rs, #0a1b2c3, 0x0a1b2c3d, swash 0.2.10\n"
    'fn t12() { let d = Dimension::D2; "/home/me/a, C:\\\\Users\\\\u, 1970-01-01, 0.10.9" }\n',
}


def picture(kind):
    """A picture of no size with one more part in it."""
    part = lambda k, d: len(d).to_bytes(4, "big") + k + d + zlib.crc32(k + d).to_bytes(4, "big")  # noqa: E731
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", bytes(13)) + part(kind, b"Author\0x") + part(b"IEND", b"")


class Folder(unittest.TestCase):
    def setUp(self):
        self.root = pathlib.Path(tempfile.mkdtemp(prefix="xiu-public-tree-")).resolve()
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        for name, text in CLEAN.items():
            self.put(name, text)

    def put(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode())

    def git(self, *words):
        subprocess.run(["git", "-c", "core.safecrlf=false", *words], cwd=self.root, capture_output=True, check=True)

    def found(self, *mine):
        return [tuple(f) for f in check_public_tree.finds(self.root, mine)[0]]


class Marks(Folder):
    def test_each_mark_is_listed(self):
        for kind, line in [
            ("task number", f"// as in {TASK}"),
            ("task number", f"fn t{TASK[1:]}_answers() {{}}"),
            ("task number", f"fn answers_t{TASK[1:]}() {{}}"),
            ("task number", f'const NAME: &str = "{TASK}";'),
            ("decision number", "// D" + "61 says so"),
            ("decision number", "// O" + "7 says so"),
            ("decision number", "// D" + "1h can add one"),
            ("decision number", "mod scene; // R" + "9a"),
            ("section of a plan", "// see design" + " §4.1"),
            ("section of a plan", "// see (" + "§4.1)"),
            ("section of a plan", "// design" + "-4.5 says so"),
            ("section of a plan", "// 1.0-" + "GAPS has it"),
            ("section of a plan", "// in the planning" + " logs"),
            ("finding of a review", "// as review" + " M3 says"),
            ("finding of a review", "// as the" + " verify says"),
            ("finding of a review", "// the third (pick" + " 3)"),
            ("finding of a review", "    /// m4" + ": a lone half"),
            ("finding of a review", "    /// m4" + " (once): a lone half"),
            ("finding of a review", "// Review R3" + " (P1): a lone half"),
            ("finding of a review", "// Verify" + " r1: a lone half"),
            ("finding of a review", "// ---- ABCD" + "-5: a lone half"),
            ("finding of a review", "// ab2-one-two" + "-03: a lone half"),
            ("finding of a review", "// a lone half (m" + "13)"),
            ("finding of a review", "// a lone half (once a panic, m" + "5)"),
            ("day of the work", f"// seen on {DAY}"),
            ("day of the work", "// until it is there (next" + " week)"),
            ("version before the first public one", f"// new in {OLD}"),
            ("version before the first public one", "// The rays (0.2" + ".0)"),
            ("version before the first public one", "// as in 0.1" + ".1's shade"),
            ("who asked for it", "// the user's" + " pick"),
            ("who asked for it", "// by owner" + " decision"),
            ("who asked for it", "// as the user" + " asked"),
            ("who asked for it", "// an X (the" + " user), each"),
            ("who asked for it", "// Your" + " rules: one"),
        ]:
            with self.subTest(line):
                found = remove_marks.marks("crates/xiu-one/src/lib.rs", f"// one\n{line}\n")
                self.assertEqual([f[:2] for f in found], [(2, kind)])

    def test_what_a_program_says_is_no_mark(self):
        for name, text in CLEAN.items():
            self.assertEqual(remove_marks.marks(name, text), [], name)
        code = f'let v = "{OLD}"; let d = "{DAY}"; let x = D' + '10; // "' + "\n"
        self.assertEqual(remove_marks.marks("a.rs", code), [])
        # the standards of HTML and CSS have sections as well
        self.assertEqual(remove_marks.marks("crates/lhtml-css/src/a.rs", "// see (§" + "4.1)\n"), [])
        self.assertEqual(remove_marks.marks("Cargo.lock", TASK), [])

    def test_a_mark_goes_on_in_the_next_line(self):
        for text in ["    /// the third (pick\n    /// 3)", "# as the\n# user" + " asked", "the user's\npick"]:
            with self.subTest(text):
                name = "a.py" if text[0] == "#" else "a.md" if text[0] == "t" else "a.rs"
                self.assertEqual([f[0] for f in remove_marks.marks(name, text)], [1])
        # what stands between two comments is not read with them
        self.assertEqual(remove_marks.marks("a.rs", f'// one\nlet v = "{OLD}"; // two'), [])

    def test_a_name_of_a_file_counts(self):
        self.assertEqual(remove_marks.marks(f"tests/t{TASK[1:]}_keys.rs", ""), [(0, "task number", f"t{TASK[1:]}")])

    def test_comments_of_every_kind_of_file_are_read(self):
        for name, text in [
            ("a.rs", f"/* one /* two */ {DAY} */"),
            ("a.wgsl", f"let a = 1.0; // {DAY}"),
            ("a.toml", f'a = "#" # {DAY}'),
            ("a.yml", f"# {DAY}"),
            ("a.py", f'"""One.\n\n{DAY}\n"""'),
            ("a.md", f"{DAY}"),
            ("a.html", f"<!-- one\n{DAY} -->"),
        ]:
            with self.subTest(name):
                self.assertEqual([f[1] for f in remove_marks.marks(name, text)], ["day of the work"])

    def test_two_kinds_are_taken_out(self):
        for old, new in [
            (f"//! The keys ({TASK}): two tables.", "//! The keys: two tables."),
            (f"//! The keys ({OLD}, design" + " §4.1 and §4.2; review M3).", "//! The keys."),
            (f"    /// {TASK}: a lone half", "    /// A lone half"),
            (f"let a = 1; // one ({DAY})", "let a = 1; // one"),
            # somebody has to read these
            (f"/// The keys ({TASK}, in two tables).", None),
            (f"/// Since {OLD} it is two.", None),
            (f'let a = "one ({TASK})";', None),
        ]:
            with self.subTest(old):
                self.assertEqual(remove_marks.cleaned("a.rs", old), new or old)

    def test_the_files_are_changed_only_when_asked(self):
        name = "crates/xiu-one/src/lib.rs"
        text = f"// One ({TASK}).\r\n// Since {OLD}.\r\n"
        self.put(name, text)
        said = io.StringIO()
        with redirect_stdout(said):
            self.assertEqual(remove_marks.main(self.root, ["--check"]), 1)
        self.assertEqual((self.root / name).read_bytes(), text.encode())
        self.assertIn("2 marks left", said.getvalue())
        with redirect_stdout(said):
            self.assertEqual(remove_marks.main(self.root, []), 1)
            self.assertEqual((self.root / name).read_bytes(), f"// One.\r\n// Since {OLD}.\r\n".encode())
            self.put(name, "// One.\n")
            self.assertEqual(remove_marks.main(self.root, ["--check"]), 0)


class PublicTree(Folder):
    def test_a_clean_tree_has_no_finds(self):
        self.assertEqual(self.found(), [])

    def test_each_kind_is_found(self):
        name = "crates/xiu-one/src/planted.rs"
        word = "nobodys" + "-program"
        check_public_tree.NAMES.append(check_public_tree.digest(word))
        self.addCleanup(check_public_tree.NAMES.pop)
        for kind, line in [
            ("task number", f"// {TASK}"),
            ("private name", f"// asks Nobodys-Program for it"),
            ("private name", f'"{word}"'),
            ("home folder", '"/home/' + 'jane/x"'),
            ("home folder", '"C:/Us' + 'ers/jane"'),
            ("home folder", '"C:\\\\Us' + 'ers\\\\jane"'),
            ("home folder", '"/mnt/c/Us' + 'ers/jane"'),
            ("mail address", '"jane@node' + '.org"'),
            ("private network address", '"192.168' + '.7.20"'),
            ("private network address", '"10.1' + '.7.20"'),
            ("private network address", '"172.20' + '.7.20"'),
            ("secret", '"ghp_' + "a1B2" * 9 + '"'),
            ("secret", '"github_' + "pat_" + "a1B2" * 9 + '"'),
            ("secret", '"glp' + "at-" + "a1B2" * 9 + '"'),
            ("secret", '"AK' + "IA" + "A1B2" * 4 + '"'),
            ("secret", '"s' + "k-" + "a1B2" * 9 + '"'),
            ("secret", '"xo' + "xb-" + "a1B2" * 9 + '"'),
            ("secret", '"AI' + "za" + ("a1B2" * 9)[:35] + '"'),
            ("secret", '"ey' + "J" + "a1B2" * 9 + ".ey" + "J" + "a1B2" * 9 + '"'),
            ("secret", "// -----BEGIN OPENSSH " + "PRIVATE KEY-----"),
            ("secret", "let pass" + 'word = "correct-horse";'),
            ("commit", "// since 0a1b" + "2c3"),
            ("dead link", "// see docs/" + "GONE.md"),
            ("licence", "// SPDX-License-" + "Identifier: GPL-3.0"),
            ("licence", "// SPDX-License-" + "Identifier: MIT AND GPL-3.0"),
            ("licence", "// under the GNU LESSER GENERAL" + " PUBLIC LICENSE"),
            ("licence", "// under the Mozilla Public" + " License, Version 2.0"),
            ("licence", "// under the SIL OPEN FONT" + " LICENSE"),
            ("licence", "// under Creative Commons" + " Attribution-ShareAlike"),
            ("licence", "// under the Eclipse Public" + " License - v 2.0"),
        ]:
            with self.subTest(line):
                self.put(name, f"// one\n{line}\n")
                self.assertEqual([f[:3] for f in self.found()], [(name, 2, kind)])
        (self.root / name).unlink()
        for kind, page in [
            ("dead link", "[a](GONE.md)"),
            ("dead link", "[a](GUIDE.md#second-steps)"),
            ("dead link", "[a](../../outside.md)"),
            ("dead link", "[a](../..)"),
            ("dead link", "[a]: GONE.md"),
        ]:
            with self.subTest(page):
                self.put("docs/planted.md", f"# A\n{page}\n")
                self.assertEqual([f[:3] for f in self.found()], [("docs/planted.md", 2, kind)])

    def test_each_file_that_does_not_belong_is_found(self):
        for name, data, kind in [
            ("docs/large.txt", b"a line\n" * 40_000, "large file"),
            ("docs/xiu.log", b"", "file that is not to be kept"),
            ("docs/key.pem", b"", "file that is not to be kept"),
            ("docs/GUIDE.md~", b"", "file that is not to be kept"),
            ("docs/.env", b"", "file that is not to be kept"),
            ("docs/node_modules/a.js", b"", "file that is not to be kept"),
            (".tool/settings.json", b"", "file that is not to be kept"),
            ("docs/a.ttf", b"", "font"),
            ("docs/a.png", picture(b"tEXt"), "note in a picture"),
            ("docs/b.png", picture(b"tIME"), "note in a picture"),
            ("docs/a.jpg", b"\xff\xd8\xff\xe1\x00\x04ab\xff\xda", "note in a picture"),
            ("docs/a.jpg", b"\xff\xd8\xff\xe0\x00\x04ab\xff\xfe\x00\x04ab\xff\xda", "note in a picture"),
            (f"docs/t{TASK[1:]}_a.txt", b"", "task number"),
            ("crates/xiu-one/Cargo.toml", b'[package]\nname = "one"\nlicense = "GPL-3.0"\n', "licence"),
            ("crates/xiu-one/Cargo.toml", b'[package]\nname = "one"\nlicense = "MIT AND GPL-3.0"\n', "licence"),
            ("crates/xiu-one/Cargo.toml", b'[package]\nname = "one"\n', "licence"),
        ]:
            with self.subTest(name):
                self.put(name, data)
                self.assertEqual([(f[0], f[2]) for f in self.found()], [(name, kind)])
                (self.root / name).unlink()
        self.put("docs/a.png", picture(b"IDAT"))
        self.assertEqual(self.found(), [])

    @unittest.skipIf(sys.platform == "win32", "making a link needs a right there")
    def test_a_link_is_found(self):
        (self.root / "docs" / "a.md").symlink_to("GUIDE.md")
        self.assertEqual(self.found(), [("docs/a.md", 0, "symbolic link", "GUIDE.md")])

    def test_the_exit_status_says_whether_there_are_finds(self):
        def run(*arguments):
            said = io.StringIO()
            with patch.object(sys, "argv", ["check", *arguments]), redirect_stdout(said), redirect_stderr(said):
                return check_public_tree.main(), said.getvalue()

        status, said = run(str(self.root))
        self.assertEqual(status, 0)
        self.assertRegex(said, r"^8 files, \d+ bytes, 0 finds\n$")
        self.put("docs/a.md", f"# A\n{DAY}\n")
        status, said = run(str(self.root))
        self.assertEqual(status, 1)
        self.assertIn(f"docs/a.md:2: day of the work: {DAY}\n", said)
        self.assertEqual(run(str(self.root), "docs")[0], 2)
        status, said = run("--you")
        self.assertEqual(status, 2)
        self.assertIn("With --me", said)
        self.assertEqual(run(str(self.root / "docs"))[0], 2)

    def test_a_file_that_git_should_have_left_out_is_found(self):
        self.put("docs/a.kept", "")
        self.git("init", "-q")
        self.git("add", "-A")
        self.assertEqual(self.found(), [])
        self.git("add", "-f", "docs/a.kept")
        self.assertEqual(self.found(), [("docs/a.kept", 0, "file that is not to be kept", "docs/a.kept")])

    def test_your_own_names_are_found_when_asked_for(self):
        self.put("docs/a.bin", b"\0\xffsaved by Jane-Doe on it\0")
        self.assertEqual(self.found(), [])
        self.assertEqual(self.found("jane-doe"), [("docs/a.bin", 1, "your own name", "jane-doe")])
        self.assertEqual(self.found("ane-doe"), [])

    def test_your_own_names_are_asked_of_the_system(self):
        asked = {"GIT_CONFIG_COUNT": "2", "GIT_CONFIG_KEY_0": "user.name", "GIT_CONFIG_VALUE_0": "Jane Doe"}
        asked |= {"GIT_CONFIG_KEY_1": "user.email", "GIT_CONFIG_VALUE_1": "7+janes" + "@node.org"}
        with (
            patch.dict("os.environ", asked),
            patch("getpass.getuser", return_value="JaneD"),
            patch("socket.gethostname", return_value="runner"),
            patch.object(pathlib.Path, "home", return_value=pathlib.Path("/there/jd2")),
        ):
            # not what many computers are called, and not what is too short to tell
            self.assertEqual(check_public_tree.my_names(), {"janed", "jane doe", "janes", "7+janes" + "@node.org"})

    def test_in_a_copy_without_git_what_was_made_there_is_not_read(self):
        self.put("target/debug/a.log", TASK)
        self.put("tools/__pycache__/a.pyc", TASK)
        self.assertEqual(self.found(), [])


class CopiedComments(unittest.TestCase):
    """The comments of the copied crates that are written anew here."""

    THEIRS = '// One.\n// Two (of a plan).\nfn a() -> &\'static str {\n    "x" // three\n}\n'
    OURS = '// One.\n// Two,\n// in more words.\nfn a() -> &\'static str {\n    "x" // four\n}\n'

    def test_what_is_recorded_makes_the_same_file(self):
        changes = copy_renderer.changed_comments(self.THEIRS, self.OURS, "a.rs")
        self.assertEqual([c["line"] for c in changes], [2, 4])
        self.assertNotIn("of a plan", json.dumps(changes))
        self.assertEqual(copy_renderer.with_our_comments(self.THEIRS, changes, "a.rs"), self.OURS)

    def test_another_comment_is_not_replaced(self):
        changes = copy_renderer.changed_comments(self.THEIRS, self.OURS, "a.rs")
        with self.assertRaisesRegex(copy_renderer.Unknown, "a.rs:2: not the comment"):
            copy_renderer.with_our_comments(self.THEIRS.replace("Two", "Three"), changes, "a.rs")

    def test_program_text_is_never_changed(self):
        ours = self.OURS.replace('"x"', '"y"')
        with self.assertRaisesRegex(copy_renderer.Unknown, "more than its comments"):
            copy_renderer.changed_comments(self.THEIRS, ours, "a.rs")
        change = {"line": 4, "lines": 1, "was": copy_renderer.mark(['    "x" // three']), "now": ['    "y"']}
        with self.assertRaisesRegex(copy_renderer.Unknown, "changes more than comments"):
            copy_renderer.with_our_comments(self.THEIRS, [change], "a.rs")

    def test_what_an_older_rust_does_not_know_is_replaced_once(self):
        for place, theirs, ours in copy_renderer.OLDER_RUST:
            with self.subTest(place):
                self.assertEqual(copy_renderer.for_older_rust(f"a\n{theirs}b\n", theirs, ours, place), f"a\n{ours}b\n")
                kept = (copy_renderer.CRATES / place).read_text("utf-8")
                self.assertTrue(ours in kept and theirs not in kept)
                for text in ["a\n", theirs * 2]:
                    with self.assertRaisesRegex(copy_renderer.Unknown, "not there once"):
                        copy_renderer.for_older_rust(text, theirs, ours, place)

    def test_the_renderers_own_name_is_replaced(self):
        own = "a-b-" + "html"
        self.assertEqual(copy_renderer.with_our_name(f'name("{own} engine")'), 'name("page renderer engine")')
        self.assertEqual(copy_renderer.with_our_name(f"{own}'s layout"), "The page renderer's layout")
        self.assertEqual(copy_renderer.with_our_name("shade" + "_0_1_2(x)"), "plain_shade(x)")


if __name__ == "__main__":
    unittest.main()
