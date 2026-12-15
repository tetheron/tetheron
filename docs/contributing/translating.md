# Translate Tetheron

Tetheron's text is written in English, and each app keeps it in one file that
can be translated without touching the code.

You need a text editor. You do not need git, a build environment or a phone,
although testing on a phone finds mistakes that reading does not. There is no
hosted translation platform. One may come later, and translations sent as
files will be carried over to it.

## Rules for translations

- Keep every placeholder. In the Android app `%1$s` stands for a text and
  `%2$d` for a number that the app fills in, and the number in it (`1$`,
  `2$`) keeps track of which is which. In the desktop app a placeholder is a
  name in braces, such as `{device}` or `{n}`. The comment above the string
  says what each one is. You may move a placeholder to where your language
  needs it. Do not translate the name inside the braces.
- Do not translate **Tetheron**, the folder name `Downloads/Tether`, or
  command names such as `tetherd`, `tether-cli` and `adb`.
- Use plain wording, and the same word for the same thing throughout. "PC"
  is the Linux computer and "pair" is what connects it to the phone.
- For a menu entry or setting of Android itself, use the wording Android
  uses in your language.
- A translation in progress can be merged. A language is offered to users
  only when every string is translated, so a half-finished language never
  shows a mix of two languages.
- Translate from the English text. Do not send machine translation that you
  have not read and corrected.

## Android app

The English text is in
[`android/app/src/main/res/values/strings.xml`](https://github.com/tetheron/tetheron/blob/main/android/app/src/main/res/values/strings.xml).
A translation is a copy of that file in a folder named after the language:
`values-ru/strings.xml` for Russian, `values-it/strings.xml` for Italian,
`values-pt-rBR/strings.xml` for Brazilian Portuguese.

1. Copy `values/strings.xml` to `values-<lang>/strings.xml`, where `<lang>`
   is the two-letter code of your language.
2. Delete every entry that has `translatable="false"`.
3. Translate the text between `<string …>` and `</string>`. Leave the
   `name="…"` part as it is. The `<!-- comments -->` give context. You can
   keep or delete them.
4. Translate each `<plurals>` entry. English has two forms, `one` and
   `other`. Add an `<item>` for every form your language has. Russian needs
   `one`, `few`, `many` and `other`, each with the placeholders of the
   English text:

   ```xml
   <plurals name="tile_connected">
       <item quantity="one">%1$d …</item>
       <item quantity="few">%1$d …</item>
       <item quantity="many">%1$d …</item>
       <item quantity="other">%1$d …</item>
   </plurals>
   ```

5. Write an apostrophe as `\'`, a double quotation mark as `\"`, a percent
   sign as `%%` in a string that has placeholders, and keep `\n`, which is a
   line break.

### Check the file

The unit tests compare every translation with the English file. They report
missing or unknown names and placeholders that differ. Run them in
`android/`:

```sh
./gradlew :app:testDebugUnitTest --tests '*TranslationsTest'
```

For a language that is not offered yet the test allows missing strings and
reports only mistakes.

### Test it on a phone

Only the languages listed in
[`android/app/src/main/res/xml/locales_config.xml`](https://github.com/tetheron/tetheron/blob/main/android/app/src/main/res/xml/locales_config.xml)
are built into the app, so add yours for the test.

1. Add a line for your language to `locales_config.xml`:

   ```xml
   <locale android:name="ru" />
   ```

2. [Build and install the debug APK](build-and-run.md#build-and-install-the-android-app).
3. On the phone, open Android's **Settings**, then **Apps**, **Tetheron**,
   **Language**, and choose your language. The rest of the phone stays in
   its own language.
4. Go through the app. Look for text that is cut off, that does not fit its
   button, or that reads wrongly in its place. The set-up screens appear
   again after you clear the app's storage, which also removes the pairing.

Leave the line in `locales_config.xml` out of your pull request unless the
translation is complete. With the line in, the test above fails for every
string that is missing.

If you cannot build the app, send the file as it is and say that it has not
been tested on a phone.

## Desktop app

The desktop app and the daemon's notifications use gettext. The English text
is collected in the template
[`desktop/po/tether.pot`](https://github.com/tetheron/tetheron/blob/main/desktop/po/tether.pot).
A translation is a file made from it and named after the language:
`desktop/po/ru.po` for Russian, `desktop/po/it.po` for Italian,
`desktop/po/pt_BR.po` for Brazilian Portuguese.

Translated: everything the app shows, the notifications the daemon posts,
the messages the daemon sends to the app, the entry in the app menu and the
description for software centres. Not translated: `tether-cli`, log
messages, and text that comes from the phone.

### Start a language

Use a `.po` editor or a text editor.

- With [Poedit](https://poedit.net/), GNOME Translation Editor or Lokalize:
  download `tether.pot`, choose "new translation from a POT file" (the
  wording differs between editors), pick your language and save the result
  as `<lang>.po`.
- With the gettext tools:

  ```sh
  cd desktop/po
  msginit --no-translator --locale=ru --input=tether.pot --output-file=ru.po
  ```

  Then edit `ru.po` in any text editor. Put your name in `Last-Translator`
  at the top if you want to be named.

In the file, `msgid` is the English text and `msgstr` is yours:

```po
#. Translators: {device} is the name of a phone.
#: crates/tether-gtk/src/widgets/files_view.rs
#, python-brace-format
msgid "Connect {device} to send files."
msgstr ""
```

- Lines that start with `#.` are comments for you. Lines with `#:` name the
  source file the text is in.
- Leave the line `#, python-brace-format` as it is. It marks text with
  placeholders, so that the check below can compare them.
- A text that counts something has one `msgstr[…]` for every plural form of
  your language. The editor, or `msginit`, sets up the right number: two
  for Italian, three for Russian.

  ```po
  msgid "{n} photo"
  msgid_plural "{n} photos"
  msgstr[0] "…"
  msgstr[1] "…"
  msgstr[2] "…"
  ```

- Keep markup such as `<b>…</b>` and translate the text inside it. An
  underscore marks the letter of a keyboard shortcut (`_Cancel`): put it
  before a letter of your word that no other entry of the same menu uses.
- A `msgstr` of the entry `translator-credits` is shown in the About
  dialog: write your name there, one name per line.
- Write `\"` for a double quotation mark inside a text and keep `\n`,
  which is a line break.

An editor marks an entry "needs work" (`#, fuzzy` in the file) when it has
guessed a translation. Check the text and remove the mark. Entries with the
mark are not used.

### Check the file

The check needs the `gettext` package and nothing else. Put your file in
`desktop/po/` and run:

```sh
desktop/po/check.sh
```

It reports text that cannot be read, placeholders that differ from the
English text, and, for a language that is offered, entries that are not
translated. For a language that is not offered yet it allows missing
entries and prints how many there are.

### Try it in the app

This needs a
[build environment for the desktop](development-environment.md). One line
compiles your file and starts the app in your language with the built-in
fake phone:

```sh
cd desktop
po/compile.sh ru && LANGUAGE=ru cargo run -p tether-gtk --features mock -- --mock
```

`po/compile.sh ru` writes `target/share/locale/ru/LC_MESSAGES/tether.mo`,
where the programs in `target/debug` look. The daemon is tried the same way:
`LANGUAGE=ru target/debug/tetherd`, as described in
[Build and run](build-and-run.md).

`LANGUAGE` takes effect only when the session's locale is not `C`,
`C.UTF-8` or `POSIX`: `echo $LANG` should print something like
`en_GB.UTF-8`. Text of
GTK itself, such as the file dialog, is in your language when the system
has that language installed.

Go through the app. Look for text that is cut off, that does not fit its
button, or that reads wrongly in its place.

If you cannot build the app, send the file as it is and say that it has not
been tried in the app.

### Offer the language

Only the languages listed in
[`desktop/po/LINGUAS`](https://github.com/tetheron/tetheron/blob/main/desktop/po/LINGUAS)
are built into the packages. When the translation is complete, add the
language code on a line of its own there and one line to the list of
installed files in
[`desktop/crates/tetherd/Cargo.toml`](https://github.com/tetheron/tetheron/blob/main/desktop/crates/tetherd/Cargo.toml)
(the comment there shows it). `desktop/po/check.sh` fails when the two
lists differ or when a listed language has an entry that is not
translated. Leave both out of your pull request while the translation is in
progress, or leave them to the maintainer.

### When the English text changes

Whoever changes text in the source runs `desktop/po/update-pot.sh` and
commits the new template; CI fails otherwise. To bring a translation up to
the new template, open it in your editor and choose "update from POT file",
or run:

```sh
cd desktop/po
msgmerge --update ru.po tether.pot
```

New entries are empty and changed ones are marked `fuzzy`.

## Send your translation

- With git: open a [pull request](pull-requests.md) that adds
  `values-<lang>/strings.xml` for the Android app, `desktop/po/<lang>.po`
  for the desktop app, or both. Add the language to `locales_config.xml`
  or to `LINGUAS` in the same pull request if the translation is complete.
- Without git: attach the file to
  [issue 13](https://github.com/tetheron/tetheron/issues/13), or to a new
  issue, and name the language. GitHub accepts the file when its name ends
  in `.txt`, for example `strings-ru.xml.txt` or `ru.po.txt`.

When English text changes or is added later, the language stays offered only
if someone updates the translation. Say in the pull request or issue whether
you want to be asked.
