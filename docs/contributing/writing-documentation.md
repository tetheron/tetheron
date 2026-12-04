# Write documentation

This page shows how to add or change a page of this documentation, and lists
the conventions every page follows.

The documentation is plain Markdown under `docs/`, built into a website with
[mdBook](https://rust-lang.github.io/mdBook/). The structure follows
[Diátaxis](https://diataxis.fr/).

## Preview the site

Install mdBook once, then serve the book from the repository root:

```sh
cargo install mdbook --locked --version 0.5.4
mdbook serve --open
```

The site rebuilds when a file changes. `mdbook build` writes it to
`target/book/`.

Before you open a pull request, build the book and check the links:

```sh
mdbook build
python3 docs/tools/check_links.py
```

CI runs the same two commands
([`.github/workflows/docs.yml`](https://github.com/Manas-salian/tether/blob/main/.github/workflows/docs.yml)).

## Add a page

1. Decide which kind of page it is (see the next section). If you cannot
   decide, the page is probably two pages.
2. Create the Markdown file in the matching directory.
3. Add it to `docs/SUMMARY.md`. A file that is not listed there is not part of
   the site, and a listed file that does not exist fails the build.
4. Link to it from the pages a reader would come from: at least the section's
   `index.md`.

## Choose the kind of page

Diátaxis sorts documentation by what the reader needs at that moment. Each
kind has its own directory and its own rules.

| Kind | Directory | The reader is | The page |
|---|---|---|---|
| Tutorial | `tutorials/`, `contributing/first-build.md` | learning, with time set aside | leads them through one concrete exercise to a result that works |
| How-to guide | `how-to/`, most of `contributing/` | at work, with a goal | lists the steps that reach that goal |
| Reference | `reference/`, `contributing/repository-layout.md`, `contributing/code-style.md` | at work, looking something up | describes the thing completely and neutrally |
| Explanation | `explanation/`, `adr/` | studying, away from the keyboard | discusses why things are the way they are |

### Tutorials

- One path, no choices. Pick the option for the reader and say so.
- Every step produces something the reader can see. Say what they should see.
- Explain only what is needed to take the next step; link to an explanation
  page for the rest.
- A tutorial must work every time. Run it from a clean state before you merge
  a change to it.
- Write "we" for what the reader and the page do together.

### How-to guides

- The title names the goal: "Pair and unpair devices", not "Pairing".
- Start from where the reader is, state what they need before they begin, and
  stop when the goal is reached.
- Steps are numbered and imperative. Options and branches are allowed ("If
  `ufw` is enabled, …").
- Do not teach and do not explain at length. One sentence of reason is fine;
  more belongs in an explanation page.

### Reference

- Structure follows the thing described: one section per command, per
  interface, per file.
- State facts. No instructions beyond a short usage example, no opinions, no
  history.
- Be complete and consistent. A missing option is a bug.
- Reference pages are checked against the code. When code changes behaviour
  that a reference page describes, the same pull request changes the page.

### Explanation

- The title could follow the word "About": "About privilege tiers".
- Give context, reasons, alternatives that were rejected, and trade-offs.
- No steps to follow. Link to the how-to guide instead.
- A decision that is expensive to reverse is recorded as an
  [architecture decision record](../adr/README.md); explanation pages summarise
  and connect the records, they do not replace them.

## Language

- British spelling, as in the rest of the project: licence (noun), set-up
  (noun), set up (verb), optimisation, colour.
- Short sentences, one idea each. Present tense, active voice.
- Address the reader as "you". Tutorials may use "we".
- Use the same word for the same thing on every page. The
  [glossary](../reference/glossary.md) is the list of record: "phone",
  "desktop" (the Linux computer), "daemon" (`tetherd`), "app" (the Tether app
  on either side; say which), "enhanced tier", "pair".
- Write user interface text exactly as it appears on screen and in bold:
  **Start service**. Write keys as `Ctrl+C`.
- No "simply", "just", "easy" or "obviously". If a step were obvious, the
  reader would not be reading it.
- Say what is true of the release a reader can install. Mark anything that
  ships later with the release it is planned for.

## Markdown conventions

- Wrap lines at about 80 columns.
- One `#` heading per page, as its first line. It is the page title.
  Sections start at `##`.
- Link to other pages with relative paths to the `.md` file:
  `[pair the devices](../how-to/pair-devices.md)`. mdBook turns them into
  links between pages and they also work on GitHub.
- Link to files outside `docs/` (source code, `CHANGELOG.md`) with a full
  `https://github.com/Manas-salian/tether/blob/main/…` URL. A relative link
  that leaves `docs/` breaks on the website.
- Fence every code block and name its language: `sh`, `toml`, `text`,
  `kotlin`, `rust`, `protobuf`.
- Commands a reader types go in `sh` blocks without a prompt character, so
  they can be copied. Show expected output in a separate `text` block.
- Write placeholders in angle brackets and say what replaces them:
  `tether-cli pair <device-id>`.
- Callouts use GitHub's alert syntax, which mdBook renders as a coloured box.
  Use them sparingly: `NOTE` for a side remark, `TIP` for a shortcut,
  `IMPORTANT` for a requirement, `WARNING` for something that loses data or
  weakens security.

  ```markdown
  > [!WARNING]
  > A debug build must be uninstalled before a release build is installed,
  > which removes the pairing.
  ```

- Use a table for a matrix, a list for a sequence, prose for reasoning.
- Diagrams are text diagrams in a `text` block, so that they can be edited
  without a tool and reviewed in a diff.

## Screenshots

Screenshots live in `docs/images/desktop/` (PNG) and `docs/images/android/`.

Desktop screenshots are taken from the app running against its built-in fake
daemon, never against a real phone, so that no personal messages, contacts or
photos end up in the repository:

```sh
cd desktop
cargo run -p tether-gtk --features mock -- --mock
```

`docs/tools/screenshots.sh` takes the whole set on a virtual display; run it
again when the user interface changes. The environment variables that put the
fake daemon into a particular state are listed in the
[`tether-gtk` README](https://github.com/Manas-salian/tether/blob/main/desktop/crates/tether-gtk/README.md).

Rules:

- Never commit a screenshot that shows a real person's name, number, message,
  photo, notification or device identifier. This includes your own.
- Give every image alternative text that says what it shows:
  `![The Messages tab with a conversation open](../images/desktop/messages.png)`.
- A screenshot supports the text; the steps must be followable without it.
- Android screenshots are placeholders for now
  (`docs/images/android/*.svg`). Replace one by adding a PNG taken on a phone
  with demonstration data and changing the link.

## Keep documentation true

- A pull request that changes behaviour changes the pages that describe it.
  The [pull request checklist](pull-requests.md) asks for this.
- A feature that ships flips its row in
  [Features and Phone Link parity](../reference/feature-parity.md) and its
  entry in the [roadmap](../roadmap.md).
- User-visible changes get a line in
  [`CHANGELOG.md`](https://github.com/Manas-salian/tether/blob/main/CHANGELOG.md),
  which the [Changelog](../reference/changelog.md) page includes.
- Do not copy a fact to a second page. Link to the page that owns it.
