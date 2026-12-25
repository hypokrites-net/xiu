"""Copies the moving backgrounds from their own repository into crates/xiu-demos.

    python tools/copy_backgrounds.py BACKGROUNDS
    python tools/copy_backgrounds.py --check BACKGROUNDS

BACKGROUNDS is a local clone of a repository that is not public. It is only read, at the revision below. With --check
nothing is written: the crate here is compared with what a copy would give, and the program ends with 1 if they differ.

The copy is made as sync_renderer.py makes that of the page renderer: without the tests, under the licence of this
repository, and with the comments that copied_differences.json has for it.
"""

import argparse
import re
import sys
from pathlib import Path

from sync_renderer import Repository, Unknown, crate, differing, read_differences, with_differences, write

REVISION = "eed6a5de101b97fcc367e6f47ea45ca79a88a117"
NAME = "xiu-demos"
# a function's name with an early version in it
OLD_NAME = {"was": r"\bshade(?:_\d){3}\b", "now": "plain_shade"}


def copy(repository, differences):
    differences = {**differences, "names": [OLD_NAME], "program": []}
    about = f"copied by tools/copy_backgrounds.py from revision {REVISION}"
    # its comments were written down with the marks still in them
    files = crate(repository, NAME, about, differences, clean=lambda _, text: text)
    return with_differences(files, differences, [NAME])[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--check", action="store_true", help="write nothing; end with 1 if the crate differs")
    parser.add_argument("backgrounds", type=Path, help="a clone of the moving backgrounds")
    given = parser.parse_args()
    try:
        files = copy(Repository(given.backgrounds, REVISION), read_differences())
    except Unknown as error:
        print(f"copy_backgrounds: nothing is written\n{error}", file=sys.stderr)
        return 2
    if given.check:
        found = list(differing(files, [NAME]))
        for file, how in found:
            print(f"crates/{file} {how}")
        print("the copy differs" if found else "the copy is the revision's")
        return 1 if found else 0
    print(f"{write(files, [NAME])} files written or removed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
