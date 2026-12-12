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
# default; `audit.html audit-capture` for the CMO audit screen; `index.html
# home-capture` for the CMO view in the home page's hero.
NAME = sys.argv[2] if len(sys.argv) > 2 else "capture"
START = f"<!-- {NAME}:start -->"
END = f"<!-- {NAME}:end -->"

root = pathlib.Path(__file__).resolve().parent.parent
page = root / "docs" / (sys.argv[1] if len(sys.argv) > 1 else "index.html")

captures = sys.stdin.read().strip()
if not captures:
    sys.exit("nothing on stdin — did `craft capture` fail?")

# The home page carries only the default palette's captures. The other six are
# the same dashboard in other colours, so a crawler reading them all counted
# 12,000 words of terminal on the page. They live in captures.html, which the
# page fetches the first time somebody picks another palette.
DEFAULT = "osaka-jade"
if NAME == "capture":
    import re

    pre = re.compile(r'<pre class="dash" data-theme="([^"]+)"[^>]*>.*?</pre>', re.S)
    rest = []

    def keep(m):
        if m.group(1) == DEFAULT:
            return m.group(0)
        rest.append(m.group(0))
        return ""

    def plate(m):
        rest.append(f'<div class="{m.group(1)}">')
        inner = pre.sub(keep, m.group(2))
        rest.append("</div>")
        return f'<div class="{m.group(1)}">{inner}</div>'

    captures = re.sub(r'<div class="(plate [a-z]+)">(.*?)</div>', plate, captures, flags=re.S)
    if len(rest) < 4:
        sys.exit("expected a wide and a narrow plate in the capture")
    (root / "docs" / "captures.html").write_text(
        "<!-- The dashboard captures in every palette but the default; "
        "index.html fetches this. Written by `make capture`. -->\n" + "\n".join(rest) + "\n"
    )

# The home page's CMO screen: one palette is the picture, and the other six
# would only be more words of terminal for a crawler to count.
if NAME == "home-capture":
    import re

    captures = re.sub(
        r'<pre class="dash" data-theme="([^"]+)"[^>]*>.*?</pre>',
        lambda m: m.group(0).replace(" hidden>", ">", 1) if m.group(1) == DEFAULT else "",
        captures,
        flags=re.S,
    )

text = page.read_text()
if START not in text or END not in text:
    sys.exit(f"{page} has no {START} / {END} markers")

head, rest = text.split(START, 1)
_, tail = rest.split(END, 1)
page.write_text(f"{head}{START}\n{captures}\n{END}{tail}")

print(f"spliced {len(captures):,} bytes into {page.relative_to(root)}")
