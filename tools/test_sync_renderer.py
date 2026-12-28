"""Tests of sync_renderer.py, with a small renderer that is made up here. They start no process.

    python -m unittest discover -s tools
"""

import io
import json
import pathlib
import shutil
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest.mock import patch

TOOLS = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))

import sync_renderer  # noqa: E402

OLD, NEW = "1" * 40, "2" * 40
NAMES = [{"was": "own-engine", "now": "page renderer"}]
LIB = """//! The boxes of own-engine.

mod flow;

// As the plan
// has it.
pub fn a() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    #[test]
    fn one() {}
}
"""
FILES = {
    "Cargo.toml": '[workspace.package]\nversion = "0.1.0"\nlicense = "0BSD"\nrepository = "https://example.org/r"\n'
    '[workspace.dependencies]\nlog = { version = "0.4", features = ["std"] }\n',
    "rustfmt.toml": "max_width = 110\n",
    "crates/lhtml-text/Cargo.toml": '[package]\nname = "lhtml-text"\ndescription = "Text of own-engine (D12)"\n'
    "version.workspace = true\nlicense.workspace = true\nrepository.workspace = true\n"
    "[dependencies]\nlog.workspace = true\n[dev-dependencies]\nother = '1'\n",
    "crates/lhtml-text/src/lib.rs": LIB,
    "crates/lhtml-text/src/flow.rs": "// Lines.\n",
    "crates/lhtml-text/tests/pages.rs": "fn page() {}\n",
    "crates/lhtml-text/fixtures/page.html": "<p>",
    "crates/lhtml-reftest/src/lib.rs": "fn page() {}\n",
}
OURS = "// Always\n// so."


class Renderer:
    """Two revisions of a repository, in the place of `Repository`."""

    revisions = {}
    BEHIND = 3

    def __init__(self, folder, revision):
        self.revision = NEW if revision == sync_renderer.BRANCH else revision
        self.files = self.revisions[self.revision]
        self.names = list(self.files)

    def read(self, name):
        return self.text(name).encode()

    def text(self, name):
        return self.files[name]

    def commits_since(self, revision, folders=()):
        def own(files):
            return {f: text for f, text in files.items() if not folders or f.startswith(tuple(folders))}

        same = folders and own(self.revisions[revision]) == own(self.files)
        return 0 if revision == self.revision or same else self.BEHIND


class Sync(unittest.TestCase):
    """The tool from the command line on, in a tree of its own."""

    def setUp(self):
        self.root = pathlib.Path(tempfile.mkdtemp(prefix="xiu-sync-")).resolve()
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        self.crates = self.root / "crates"
        self.crates.mkdir()
        (self.root / "deny.toml").write_text('[licenses]\nallow = ["BSD-3-Clause"]\n')
        (self.root / "Cargo.toml").write_text('[workspace.package]\nlicense = "BSD-3-Clause"\n')
        (self.crates / "RENDERER.txt").write_text(f"commit\n{OLD}\n")
        # the manifests name it
        (self.root / "tools").mkdir()
        (self.root / "tools/sync_renderer.py").touch()
        self.differences = self.root / "copied_differences.json"
        self.keep({"names": NAMES, "program": [], "comments": {}})
        Renderer.revisions = {OLD: dict(FILES), NEW: dict(FILES)}
        for name, value in {
            "Repository": Renderer,
            "PAGE": ["text"],
            "ROOT": self.root,
            "CRATES": self.crates,
            "DIFFERENCES": self.differences,
        }.items():
            replaced = patch.object(sync_renderer, name, value)
            replaced.start()
            self.addCleanup(replaced.stop)

    def keep(self, differences):
        self.differences.write_text(json.dumps(differences), "utf-8")

    def kept(self):
        return json.loads(self.differences.read_text("utf-8"))

    def run_tool(self, *words):
        said = io.StringIO()
        arguments = ["sync", "--from", "there", *words]
        with patch.object(sys, "argv", arguments), redirect_stdout(said), redirect_stderr(said):
            return sync_renderer.main(), said.getvalue()

    def tree(self):
        return {f.relative_to(self.crates).as_posix(): f.read_bytes() for f in self.crates.rglob("*") if f.is_file()}

    def change(self, name, old, new, revisions=(NEW,)):
        for revision in revisions:
            files = Renderer.revisions[revision]
            self.assertIn(old, files[name])
            files[name] = files[name].replace(old, new)

    def with_our_comment(self):
        """The first copy, with one comment written anew and recorded."""
        self.assertEqual(self.run_tool()[0], 0)
        lib = self.crates / "lhtml-text/src/lib.rs"
        lib.write_bytes(lib.read_bytes().replace(b"// As the plan\n// has it.", OURS.encode()))
        self.assertEqual(self.run_tool("--record"), (0, "1 comments written down\n"))
        return lib

    def test_a_copy_has_the_crates_without_their_tests(self):
        status, said = self.run_tool()
        self.assertEqual((status, said), (0, "4 files written or removed, 0 places left to change\n"))
        tree = self.tree()
        self.assertEqual(
            sorted(tree),
            ["RENDERER.txt"]
            + [f"lhtml-text/{f}" for f in ["Cargo.toml", "rustfmt.toml", "src/flow.rs", "src/lib.rs"]],
        )
        self.assertIn(NEW.encode(), tree["RENDERER.txt"])
        lib = LIB.split("\n#[cfg(test)]")[0].replace("own-engine", "page renderer")
        self.assertEqual(tree["lhtml-text/src/lib.rs"].decode(), lib)
        self.assertEqual(
            tree["lhtml-text/Cargo.toml"].decode().split("\n", 1)[1],
            '[package]\nname = "lhtml-text"\ndescription = "Text of page renderer"\nversion = "0.1.0"\n'
            "license.workspace = true\nrepository.workspace = true\n\n"
            '[dependencies]\nlog = { version = "0.4", features = ["std"] }\n',
        )
        self.assertEqual(self.run_tool(), (0, "0 files written or removed, 0 places left to change\n"))

    def test_fields_for_tests_alone_are_left_out(self):
        """A field under #[cfg(test)] goes with its value, and its neighbours stay. Left in, the copy would hold a field
        that only the renderer's own tests use; cut too far, the field after it would be gone."""
        text = (
            "struct A {\n    /// Kept.\n    a: u32,\n    /// For tests.\n    #[cfg(test)]\n    b: Cell<usize>,\n    c: u8,\n}\n"
            "fn f() -> A {\n    A {\n        a: 1,\n        #[cfg(test)]\n        b: g(1, 2),\n        c: 3,\n    }\n}\n"
        )
        copied = sync_renderer.without_tests(text, "a.rs")
        self.assertNotIn("b:", copied)
        self.assertNotIn("For tests", copied)
        for kept in ("/// Kept.", "a: u32,", "c: u8,", "a: 1,", "c: 3,"):
            self.assertIn(kept, copied)
        with self.assertRaises(sync_renderer.Unknown):
            sync_renderer.without_tests("struct A {\n    #[cfg(test)]\n    b: Map<\n        A,\n        B,\n    >,\n}\n", "a.rs")

    def test_what_is_gone_there_goes_here(self):
        self.run_tool()
        self.change("crates/lhtml-text/src/lib.rs", "mod flow;\n", "")
        self.assertIn("2 files written or removed", self.run_tool()[1])
        self.assertNotIn("lhtml-text/src/flow.rs", self.tree())

    def test_our_comment_stays_wherever_its_place_moves(self):
        lib = self.with_our_comment()
        self.assertNotIn("plan", self.differences.read_text())
        self.change("crates/lhtml-text/src/lib.rs", "mod flow;\n", "mod flow;\n\npub const B: u32 = 2;\n")
        self.assertEqual(self.run_tool()[0], 0)
        self.assertIn(f"B: u32 = 2;\n\n{OURS}\npub fn a()", lib.read_text())

    def test_comments_are_recorded_against_the_commit_that_was_copied(self):
        self.with_our_comment()
        (self.crates / "RENDERER.txt").write_text(f"commit\n{OLD}\n")
        self.change("crates/lhtml-text/src/lib.rs", "    1", "    3")
        self.assertEqual(self.run_tool("--record"), (0, "1 comments written down\n"))

    def test_a_difference_that_does_not_fit_writes_nothing(self):
        self.with_our_comment()
        before = self.tree()
        self.change("crates/lhtml-text/src/lib.rs", "// has it.", "// has it now.")
        self.change("crates/lhtml-text/src/flow.rs", "Lines", "Rows")
        status, said = self.run_tool()
        self.assertEqual(status, 2)
        self.assertIn("lhtml-text/src/lib.rs: a comment is there 0 times, not once; here it is: // Always // so.", said)
        self.assertEqual(self.tree(), before)
        # it is written when asked for, and says what is left
        status, said = self.run_tool("--draft")
        self.assertEqual(status, 1)
        self.assertIn("1 places left to change", said)
        self.assertIn(b"has it now", self.tree()["lhtml-text/src/lib.rs"])
        # ours is not dropped without a word
        said = f"0 comments written down\nlhtml-text/src/lib.rs: this comment of ours is no longer kept:\n{OURS}\n"
        self.assertEqual(self.run_tool("--record"), (0, said))
        self.assertEqual(self.run_tool()[0], 0)

    def test_a_difference_in_the_program_must_fit_once(self):
        change = {"file": "lhtml-text/src/lib.rs", "was": ["    1"], "now": ["    2"], "why": "an older Rust"}
        self.keep({"names": NAMES, "program": [change], "comments": {}})
        self.assertEqual(self.run_tool()[0], 0)
        self.assertIn(b"u32 {\n    2\n}", self.tree()["lhtml-text/src/lib.rs"])
        before = self.tree()
        for new in ["    3", "    1\n    1"]:
            Renderer.revisions[NEW] = dict(FILES)
            self.change("crates/lhtml-text/src/lib.rs", "    1", new)
            status, said = self.run_tool()
            self.assertEqual((status, "not there once: an older Rust" in said), (2, True))
        Renderer.revisions[NEW] = dict(FILES)
        self.keep({"names": NAMES, "program": [{**change, "file": "lhtml-text/src/gone.rs"}], "comments": {}})
        self.assertIn("lhtml-text/src/gone.rs: not in the revision", self.run_tool()[1])
        self.assertEqual(self.tree(), before)

    def test_what_the_public_tree_would_refuse_is_not_written(self):
        before = self.tree()
        self.change("crates/lhtml-text/src/flow.rs", "Lines.", "Lines of " + "T" + "1234.")
        status, said = self.run_tool()
        self.assertEqual(status, 2)
        self.assertIn("crates/lhtml-text/src/flow.rs:1: task number", said)
        self.assertEqual(self.tree(), before)

    def test_data_and_licences_that_are_not_known_are_refused(self):
        Renderer.revisions[NEW]["crates/lhtml-text/src/words.txt"] = "a"
        self.assertIn("words.txt: data that this script does not know", self.run_tool()[1])
        Renderer.revisions[NEW] = dict(FILES)
        self.change("Cargo.toml", "0BSD", "MPL-2.0")
        self.assertIn("no rule for the licence 'MPL-2.0'", self.run_tool()[1])
        self.assertEqual(list(self.tree()), ["RENDERER.txt"])

    def test_check_says_how_far_behind_and_writes_nothing(self):
        lib = self.with_our_comment()
        (self.crates / "RENDERER.txt").write_text(f"commit\n{OLD}\n")
        before = self.tree()
        self.change("crates/lhtml-text/src/lib.rs", "// has it.", "// has it now.")
        status, said = self.run_tool("--check")
        self.assertEqual(status, 1)
        self.assertIn(f"{OLD[:12]}, 3 commits behind; 3 of them change what is copied", said)
        self.assertIn("0 files are not what the copy gives", said)
        self.assertEqual(self.tree(), before)
        # a version that the crates share is copied too, a page of a test is not
        Renderer.revisions[NEW] = dict(FILES)
        self.change("crates/lhtml-reftest/src/lib.rs", "page", "pages")
        self.assertEqual(self.run_tool("--check")[0], 0)
        self.change("Cargo.toml", '"0.4"', '"0.5"')
        self.assertEqual(self.run_tool("--check")[0], 1)
        # what was changed by hand is told, whatever is new there
        (self.crates / "RENDERER.txt").write_text(f"commit\n{NEW}\n")
        Renderer.revisions[NEW] = dict(FILES)
        self.assertEqual(self.run_tool("--check")[0], 0)
        lib.write_bytes(lib.read_bytes().replace(b"    1", b"    2"))
        status, said = self.run_tool("--check")
        self.assertEqual(status, 1)
        self.assertIn("crates/lhtml-text/src/lib.rs differs\n1 files are not", said)
        # and is no comment that can be recorded
        status, said = self.run_tool("--record")
        self.assertEqual((status, "differs in more than its comments" in said), (2, True))


class CopiedComments(unittest.TestCase):
    """The comments of the copied crates that are written anew here."""

    THEIRS = '// One.\n// Two (of a plan).\nfn a() -> &\'static str {\n    "x" // three\n}\n'
    OURS = '// One.\n// Two,\n// in more words.\nfn a() -> &\'static str {\n    "x" // four\n}\n'

    def test_what_is_recorded_makes_the_same_file(self):
        changes = sync_renderer.changed_comments(self.THEIRS, self.OURS, "a.rs")
        self.assertEqual(len(changes), 2)
        self.assertNotIn("of a plan", json.dumps(changes))
        self.assertEqual(sync_renderer.with_our_comments(self.THEIRS, changes, "a.rs"), (self.OURS, []))

    def test_a_comment_that_stands_there_twice_is_told_by_what_is_before_it(self):
        theirs = "// a\nfn a() {}\n// a\nfn b() {}\n"
        ours = "// a\nfn a() {}\n// b\nfn b() {}\n"
        changes = sync_renderer.changed_comments(theirs, ours, "a.rs")
        self.assertEqual(sync_renderer.with_our_comments(f"\n{theirs}", changes, "a.rs"), (f"\n{ours}", []))
        with self.assertRaisesRegex(sync_renderer.Unknown, "2 times, not once"):
            sync_renderer.with_our_comments(theirs * 2, changes, "a.rs")

    def test_program_text_is_never_changed(self):
        change = {"lines": 1, "was": sync_renderer.mark(['    "x" // three']), "now": ['    "y"']}
        with self.assertRaisesRegex(sync_renderer.Unknown, "changes more than comments"):
            sync_renderer.with_our_comments(self.THEIRS, [change], "a.rs")

    def test_the_names_that_are_replaced_are_in_the_file_of_differences(self):
        names, own = sync_renderer.read_differences()["names"], "a-b-" + "html"
        self.assertEqual(sync_renderer.with_our_name(f'name("{own} engine")', names), 'name("page renderer engine")')
        self.assertEqual(sync_renderer.with_our_name(f"{own}'s layout", names), "The page renderer's layout")


if __name__ == "__main__":
    unittest.main()
