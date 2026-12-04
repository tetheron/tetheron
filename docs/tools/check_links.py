#!/usr/bin/env python3
"""Check the documentation's internal links.

Run from anywhere: python3 docs/tools/check_links.py

Checks, for every Markdown file under docs/:
  * relative links and images point to a file that exists inside docs/
    (a relative link that leaves docs/ breaks on the website);
  * a link to a Markdown page points to a page listed in SUMMARY.md;
  * a `#fragment` on a link to a Markdown page matches a heading there.
And for the book as a whole:
  * every Markdown file is listed in SUMMARY.md, except those in UNLISTED.

External (http, https, mailto) links are not fetched.
Exits with status 1 when it finds a problem. Standard library only.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

DOCS = Path(__file__).resolve().parent.parent

# Files that are deliberately not pages of the book.
UNLISTED = {
    "SUMMARY.md",
    "handoff.md",  # maintainer's session hand-off, not reader documentation
}

LINK = re.compile(r"!?\[(?:[^\]\\]|\\.)*\]\(\s*<?([^)\s>]+)>?(?:\s+\"[^\"]*\")?\s*\)")
FENCE = re.compile(r"^\s*(```|~~~)")
INLINE_CODE = re.compile(r"`[^`\n]*`")
HEADING = re.compile(r"^#{1,6}\s+(.*?)\s*#*\s*$")


def prose_lines(text: str):
    """Yield (line number, line) outside fenced code, with inline code removed."""
    fence = None
    for number, line in enumerate(text.splitlines(), 1):
        match = FENCE.match(line)
        if match:
            if fence is None:
                fence = match.group(1)
            elif match.group(1) == fence:
                fence = None
            continue
        if fence is None:
            yield number, INLINE_CODE.sub("", line)


def slug(heading: str) -> str:
    """The id mdBook gives a heading."""
    heading = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading)  # link text only
    heading = heading.replace("`", "").strip().lower()
    out = []
    for char in heading:
        if char.isalnum() or char in "_-":
            out.append(char)
        elif char.isspace():
            out.append("-")
    return "".join(out)


def anchors(path: Path) -> set[str]:
    found: set[str] = set()
    counts: dict[str, int] = {}
    fence = None
    for line in path.read_text(encoding="utf-8").splitlines():
        match = FENCE.match(line)
        if match:
            if fence is None:
                fence = match.group(1)
            elif match.group(1) == fence:
                fence = None
            continue
        if fence is not None:
            continue
        match = HEADING.match(line)
        if not match:
            continue
        base = slug(match.group(1))
        seen = counts.get(base, 0)
        counts[base] = seen + 1
        found.add(base if seen == 0 else f"{base}-{seen}")
    return found


def main() -> int:
    problems: list[str] = []
    summary = (DOCS / "SUMMARY.md").read_text(encoding="utf-8")
    listed = {
        (DOCS / target).resolve()
        for target in LINK.findall(summary)
        if target.endswith(".md")
    }
    pages = sorted(DOCS.rglob("*.md"))

    for page in pages:
        rel = page.relative_to(DOCS).as_posix()
        if page.resolve() not in listed and rel not in UNLISTED:
            problems.append(f"{rel}: not listed in SUMMARY.md")

    anchor_cache: dict[Path, set[str]] = {}
    for page in pages:
        rel = page.relative_to(DOCS).as_posix()
        if rel == "SUMMARY.md":
            continue
        for number, line in prose_lines(page.read_text(encoding="utf-8")):
            for target in LINK.findall(line):
                if re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*:", target):
                    continue  # http:, https:, mailto:
                path_part, _, fragment = target.partition("#")
                dest = (page.parent / path_part).resolve() if path_part else page.resolve()
                where = f"{rel}:{number}: {target}"
                if DOCS not in dest.parents and dest != DOCS:
                    problems.append(f"{where}: leaves docs/ (use a GitHub URL)")
                    continue
                if not dest.exists():
                    problems.append(f"{where}: no such file")
                    continue
                if dest.suffix != ".md":
                    continue
                if dest not in listed and page.resolve() in listed:
                    problems.append(f"{where}: page is not in SUMMARY.md")
                if fragment:
                    if dest not in anchor_cache:
                        anchor_cache[dest] = anchors(dest)
                    if fragment.lower() not in anchor_cache[dest]:
                        problems.append(f"{where}: no heading with that anchor")

    for problem in problems:
        print(problem)
    print(f"{len(pages)} files checked, {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
