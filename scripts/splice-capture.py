#!/usr/bin/env python3
"""Splice `craft capture` output into the site, reading the HTML on stdin.

The captures sit between two markers so regenerating them is a replace rather
than a hand-edit. They used to be maintained by hand, which is how the page came
to advertise a panel the dashboard had stopped drawing. Run it through
`make capture`, which builds the binary first.
"""

import pathlib
import sys

# `splice-capture.py [page] [marker]`: the dashboard into index.html by
# default; `audit.html audit-capture` for the CMO audit screen.
NAME = sys.argv[2] if len(sys.argv) > 2 else "capture"
START = f"<!-- {NAME}:start -->"
END = f"<!-- {NAME}:end -->"

root = pathlib.Path(__file__).resolve().parent.parent
page = root / "docs" / (sys.argv[1] if len(sys.argv) > 1 else "index.html")

captures = sys.stdin.read().strip()
if not captures:
    sys.exit("nothing on stdin — did `craft capture` fail?")

text = page.read_text()
if START not in text or END not in text:
    sys.exit(f"{page} has no {START} / {END} markers")

head, rest = text.split(START, 1)
_, tail = rest.split(END, 1)
page.write_text(f"{head}{START}\n{captures}\n{END}{tail}")

print(f"spliced {len(captures):,} bytes into {page.relative_to(root)}")
