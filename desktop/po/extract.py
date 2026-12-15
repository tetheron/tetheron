#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Collect the translatable text of the Rust sources into a PO template.

Usage: extract.py <workspace dir> <source dir>...   (template on stdout)

Called by update-pot.sh. xgettext reads Rust only from version 0.24 on
(docs/adr/0021-localisation.md), so this script finds the calls of the
functions of crates/tether-i18n by name:

    gettext("…")                       gettext_f("…", &[…])
    pgettext("context", "…")           pgettext_f("context", "…", &[…])
    ngettext("one", "other", n)        ngettext_f("one", "other", n, &[…])

The message arguments must be string literals; anything else is an error,
because such a call could never be translated. A comment that starts with
"Translators:" is attached to the next call of the same statement.

The output does not depend on the machine or the day: files in path order,
messages in source order, references without line numbers, no dates.
"""

import os
import sys

# name -> (index of msgctxt or None, index of msgid, index of msgid_plural or None)
KEYWORDS = {
    "gettext": (None, 0, None),
    "gettext_f": (None, 0, None),
    "pgettext": (0, 1, None),
    "pgettext_f": (0, 1, None),
    "ngettext": (None, 0, 1),
    "ngettext_f": (None, 0, 1),
}
# Messages of these functions carry {name} placeholders. The flag makes
# msgfmt --check-format compare them between msgid and msgstr.
FORMAT_KEYWORDS = {"gettext_f", "pgettext_f", "ngettext_f"}
FORMAT_FLAG = "python-brace-format"
COMMENT_TAG = "Translators:"

HEADER = r'''# Text of the Tetheron desktop app and daemon (text domain "tether").
# Copyright (C) Tetheron contributors
# This file is distributed under the same license as the tetheron package.
# How to translate: https://tetheron.github.io/tetheron/contributing/translating.html
#
#, fuzzy
msgid ""
msgstr ""
"Project-Id-Version: tetheron\n"
"Report-Msgid-Bugs-To: https://github.com/tetheron/tetheron/issues\n"
"PO-Revision-Date: YEAR-MO-DA HO:MI+ZONE\n"
"Last-Translator: FULL NAME <EMAIL@ADDRESS>\n"
"Language-Team: LANGUAGE <LL@li.org>\n"
"Language: \n"
"MIME-Version: 1.0\n"
"Content-Type: text/plain; charset=UTF-8\n"
"Content-Transfer-Encoding: 8bit\n"
"Plural-Forms: nplurals=INTEGER; plural=EXPRESSION;\n"
'''


class ExtractError(Exception):
    pass


def is_ident_start(c):
    return c.isalpha() or c == "_"


def is_ident(c):
    return c.isalnum() or c == "_"


def unescape(body, where):
    """The value of a Rust string literal's body (without the quotes)."""
    out = []
    i = 0
    n = len(body)
    while i < n:
        c = body[i]
        if c != "\\":
            out.append(c)
            i += 1
            continue
        i += 1
        if i >= n:
            raise ExtractError(f"{where}: unfinished escape")
        e = body[i]
        i += 1
        if e == "n":
            out.append("\n")
        elif e == "t":
            out.append("\t")
        elif e == "r":
            out.append("\r")
        elif e == "0":
            out.append("\0")
        elif e in "\\\"'":
            out.append(e)
        elif e == "x":
            out.append(chr(int(body[i : i + 2], 16)))
            i += 2
        elif e == "u":
            if body[i] != "{":
                raise ExtractError(f"{where}: bad \\u escape")
            close = body.index("}", i)
            out.append(chr(int(body[i + 1 : close].replace("_", ""), 16)))
            i = close + 1
        elif e == "\n":
            # Line continuation: the line break and the white space after it
            # are not part of the string.
            while i < n and body[i] in " \t\n\r":
                i += 1
        else:
            raise ExtractError(f"{where}: unknown escape \\{e}")
    return "".join(out)


def tokenize(text, path):
    """Yield (kind, value, line): kind is ident, str, punct or comment.

    Comments are yielded only when they carry the translator tag.
    """
    i = 0
    n = len(text)
    line = 1
    while i < n:
        c = text[i]
        if c == "\n":
            line += 1
            i += 1
        elif c in " \t\r":
            i += 1
        elif text.startswith("//", i):
            end = text.find("\n", i)
            if end == -1:
                end = n
            body = text[i + 2 : end].lstrip("/!").strip()
            yield ("comment", body, line)
            i = end
        elif text.startswith("/*", i):
            depth = 1
            start_line = line
            j = i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                elif text.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    if text[j] == "\n":
                        line += 1
                    j += 1
            body = " ".join(text[i + 2 : j - 2].split())
            yield ("comment", body, start_line)
            i = j
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            if j >= n:
                raise ExtractError(f"{path}:{line}: unterminated string")
            body = text[i + 1 : j]
            yield ("str", unescape(body, f"{path}:{line}"), line)
            line += body.count("\n")
            i = j + 1
        elif c == "'":
            # A character literal ('a', '\n', '\u{1f600}') or a lifetime ('a).
            if i + 1 < n and text[i + 1] == "\\":
                j = text.index("'", i + 3)
                yield ("punct", "'", line)
                i = j + 1
            elif i + 2 < n and text[i + 2] == "'":
                yield ("punct", "'", line)
                i += 3
            else:
                i += 1
                while i < n and is_ident(text[i]):
                    i += 1
                yield ("punct", "'", line)
        elif is_ident_start(c):
            j = i
            while j < n and is_ident(text[j]):
                j += 1
            word = text[i:j]
            # Raw and byte strings: r"…", r#"…"#, b"…", br#"…"#.
            if word in ("r", "br", "b", "c", "cr") and j < n and text[j] in '"#':
                raw = "r" in word
                k = j
                hashes = 0
                while raw and k < n and text[k] == "#":
                    hashes += 1
                    k += 1
                if k < n and text[k] == '"':
                    if raw:
                        close = text.find('"' + "#" * hashes, k + 1)
                        if close == -1:
                            raise ExtractError(f"{path}:{line}: unterminated raw string")
                        body = text[k + 1 : close]
                        yield ("str", body, line)
                        line += body.count("\n")
                        i = close + 1 + hashes
                    else:
                        m = k + 1
                        while m < n and text[m] != '"':
                            m += 2 if text[m] == "\\" else 1
                        body = text[k + 1 : m]
                        # A byte string is never a message; keep it opaque.
                        yield ("punct", "bytes", line)
                        line += body.count("\n")
                        i = m + 1
                    continue
            yield ("ident", word, line)
            i = j
        else:
            yield ("punct", c, line)
            i += 1


def read_arguments(tokens, pos):
    """The top-level arguments of the call whose "(" is at tokens[pos].

    Returns a list of token lists.
    """
    args = [[]]
    depth = 0
    i = pos
    while i < len(tokens):
        kind, value, _ = tokens[i]
        if kind == "punct" and value in "([{":
            depth += 1
            if depth > 1:
                args[-1].append(tokens[i])
        elif kind == "punct" and value in ")]}":
            depth -= 1
            if depth == 0:
                break
            args[-1].append(tokens[i])
        elif kind == "punct" and value == "," and depth == 1:
            args.append([])
        elif kind != "comment":
            args[-1].append(tokens[i])
        i += 1
    if args and not args[-1]:
        args.pop()  # trailing comma
    return args


def literal(arg, where, name):
    if len(arg) == 1 and arg[0][0] == "str":
        return arg[0][1]
    raise ExtractError(
        f"{where}: the message of {name}() must be one string literal, "
        "so that it can be collected for translation"
    )


def extract_file(path, shown):
    """Messages of one file: list of (ctxt, msgid, plural, comment, is_format)."""
    with open(path, encoding="utf-8") as handle:
        tokens = list(tokenize(handle.read(), shown))
    found = []
    comment = []  # pending translator comment lines
    in_comment = False  # the previous token was a line of that comment
    i = 0
    while i < len(tokens):
        kind, value, line = tokens[i]
        if kind == "comment":
            if value.startswith(COMMENT_TAG):
                comment = [value]
                in_comment = True
            elif in_comment and value:
                comment.append(value)
            else:
                in_comment = False
            i += 1
            continue
        in_comment = False
        if kind == "punct" and value == ";":
            comment = []
        if (
            kind == "ident"
            and value in KEYWORDS
            and i + 1 < len(tokens)
            and tokens[i + 1][:2] == ("punct", "(")
            and not (i > 0 and tokens[i - 1][:2] == ("ident", "fn"))
        ):
            where = f"{shown}:{line}"
            ctxt_at, id_at, plural_at = KEYWORDS[value]
            args = read_arguments(tokens, i + 1)
            if len(args) <= max(x for x in (ctxt_at, id_at, plural_at) if x is not None):
                raise ExtractError(f"{where}: too few arguments for {value}()")
            msgid = literal(args[id_at], where, value)
            if not msgid:
                raise ExtractError(f"{where}: empty message")
            ctxt = literal(args[ctxt_at], where, value) if ctxt_at is not None else None
            plural = literal(args[plural_at], where, value) if plural_at is not None else None
            found.append((ctxt, msgid, plural, " ".join(comment), value in FORMAT_KEYWORDS))
            comment = []
        i += 1
    return found


def po_string(text):
    """`text` as the quoted lines of a PO string, one line per line break."""
    escaped = (
        text.replace("\\", "\\\\").replace('"', '\\"').replace("\t", "\\t").replace("\r", "\\r")
    )
    parts = escaped.split("\n")
    lines = [part + "\\n" for part in parts[:-1]]
    if parts[-1]:
        lines.append(parts[-1])
    if len(lines) <= 1:
        return '"' + (lines[0] if lines else "") + '"'
    return '""\n' + "\n".join('"' + chunk + '"' for chunk in lines)


def main(argv):
    if len(argv) < 3:
        sys.stderr.write(__doc__)
        return 2
    workspace = os.path.abspath(argv[1])
    files = []
    for source_dir in argv[2:]:
        for root, dirs, names in os.walk(os.path.join(workspace, source_dir)):
            dirs.sort()
            for name in names:
                if name.endswith(".rs"):
                    files.append(os.path.join(root, name))
    files.sort(key=lambda p: os.path.relpath(p, workspace))

    # (ctxt, msgid) -> entry; dicts keep insertion order.
    entries = {}
    errors = []
    for path in files:
        shown = os.path.relpath(path, workspace)
        try:
            found = extract_file(path, shown)
        except ExtractError as error:
            errors.append(str(error))
            continue
        for ctxt, msgid, plural, comment, is_format in found:
            entry = entries.setdefault(
                (ctxt, msgid),
                {"plural": plural, "comments": [], "files": [], "format": False},
            )
            if plural != entry["plural"]:
                if plural is not None and entry["plural"] is not None:
                    errors.append(f"{shown}: {msgid!r} is used with two different plural texts")
                elif plural is not None:
                    entry["plural"] = plural
            if comment and comment not in entry["comments"]:
                entry["comments"].append(comment)
            if shown not in entry["files"]:
                entry["files"].append(shown)
            entry["format"] = entry["format"] or is_format
    if errors:
        for error in errors:
            sys.stderr.write(f"extract.py: {error}\n")
        return 1

    out = [HEADER]
    for (ctxt, msgid), entry in entries.items():
        out.append("")
        for comment in entry["comments"]:
            out.append("#. " + comment)
        for shown in entry["files"]:
            out.append("#: " + shown)
        if entry["format"]:
            out.append("#, " + FORMAT_FLAG)
        if ctxt is not None:
            out.append("msgctxt " + po_string(ctxt))
        out.append("msgid " + po_string(msgid))
        if entry["plural"] is not None:
            out.append("msgid_plural " + po_string(entry["plural"]))
            out.append('msgstr[0] ""')
            out.append('msgstr[1] ""')
        else:
            out.append('msgstr ""')
    sys.stdout.write("\n".join(out) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
