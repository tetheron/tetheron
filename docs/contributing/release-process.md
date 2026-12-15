# Package and release

This page is for maintainers. It shows how to cut a release and how to build
the Debian package, the tarball, the AppImage and a signed APK on your own
machine.

A release is these files, attached to one GitHub release of
[`tetheron/tetheron`](https://github.com/tetheron/tetheron/releases):

| Asset | Built from |
|---|---|
| `tether_<version>-1_amd64.deb` | the `desktop/` workspace: `tetherd`, `tether` and `tether-cli` in one package |
| `tether-<version>-linux-x86_64.tar.gz` | the same programs and files with `install.sh`, for distributions without a Debian package (from 0.5.0) |
| `Tetheron-<version>-x86_64.AppImage` | the same programs with GTK 4 and libadwaita in one file (after 0.5.0) |
| `Tetheron-<version>-x86_64.AppImage.zsync` | lets update tools fetch only the changed parts of the AppImage |
| `tether-android-<version>.apk` | `android/`, signed with the project key |
| `SHA256SUMS` | checksums of the five files, written by CI |

GitHub releases are the only distribution channel. A Flatpak is planned (see
the [roadmap](../roadmap.md)).

Versions follow [Semantic Versioning](https://semver.org/). Before 1.0 a
minor bump marks a feature release and may extend the wire protocol
additively.

## Before you begin

You need:

- push access to the repository and the
  [GitHub CLI](https://cli.github.com/) (`gh`), signed in,
- the signing secrets set in the repository (see
  [Sign the APK](#sign-the-apk)),
- a tree on `main` in which every feature that ships is documented and
  listed under "Unreleased" in `CHANGELOG.md`.

## Cut a release

1. Bump the version in two files:

   | File | Field |
   |---|---|
   | `desktop/Cargo.toml` | `version` under `[workspace.package]`, which all six crates inherit |
   | `android/app/build.gradle.kts` | `versionName` (the same string) and `versionCode` (an integer that increases by one with every release) |

   Build the desktop workspace once so that `desktop/Cargo.lock` picks up
   the new version, and commit the lock file with the bump.

2. Update
   [`CHANGELOG.md`](https://github.com/tetheron/tetheron/blob/main/CHANGELOG.md):
   rename the "Unreleased" section to `## [<version>] - <YYYY-MM-DD>`, start
   a new empty "Unreleased" section if work continues, and add the compare
   link at the end of the file:

   ```markdown
   [<version>]: https://github.com/tetheron/tetheron/compare/v<previous>...v<version>
   ```

   List what was not verified on a real phone under "Known limitations" or
   "Notes".

3. Update the pages that name the current release: the status line and the
   "Available now" column in
   [`README.md`](https://github.com/tetheron/tetheron/blob/main/README.md),
   the status of the shipped rows in the
   [feature table](../reference/feature-parity.md), and the milestone's
   status paragraph in the [roadmap](../roadmap.md).

4. Run the checks with the toolchain CI uses. CI takes the latest stable
   Rust, so update first:

   ```sh
   rustup update stable
   cd desktop
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

   ```sh
   cd android
   ./gradlew :app:testDebugUnitTest :app:assembleDebug
   ```

5. Commit as `chore(release): <version>`, push to `main`, and wait until
   all workflows are green.

6. Create an annotated tag whose name starts with `v` and push it:

   ```sh
   git tag -a v<version> -m "<message>"
   git push origin v<version>
   ```

7. Wait for the tag's workflows. They create a draft release for the tag
   and attach the assets to it (see [What CI builds](#what-ci-builds)).

8. Check `SHA256SUMS`. CI writes it over all files of the draft, after the
   Desktop and after the Android workflow. Wait until the last run of the
   workflow "Release checksums" for the tag is green, download the draft's
   files into an empty directory and run there:

   ```sh
   gh release download v<version>
   sha256sum -c SHA256SUMS
   ```

   The command must print `OK` for five files: the `.deb`, the tarball, the
   AppImage, its `.zsync` file and the APK. If one is missing, its workflow
   failed or is still running. After a re-run that changed the draft's
   files, start "Release checksums" by hand:

   ```sh
   gh workflow run release-checksums.yml -f tag=v<version>
   ```

9. Check the draft: the APK is signed with the project key (signer
   certificate SHA-256
   `dd87db65274499ba7aab364bce0bf70662dca61de6e2119ba4f97b56288c57cf`), the
   `.deb` installs on a clean supported system, `./install.sh --check`
   from the unpacked tarball reports no program that cannot start, and the
   AppImage prints its version with `--version` and passes `--check`.

10. Publish. Replace the placeholders with the title and a file that holds
    the release notes:

    ```sh
    gh release edit v<version> --title "<title>" --notes-file <file> --draft=false --latest
    ```

    CI does not change the files of a published release. `SHA256SUMS` is
    final from this point.

## What CI builds

Pushing a tag that matches `v*` runs the normal checks, then the jobs
below. The build jobs have read access only. In each workflow one small job,
`publish`, has write access: it takes the finished files and attaches them
to the draft release through `.github/scripts/release-upload.sh`. The two
`publish` jobs share a concurrency group, so they run one after the other
and the draft is created once.

| Workflow | Job | Steps | Result |
|---|---|---|---|
| [`desktop.yml`](https://github.com/tetheron/tetheron/blob/main/.github/workflows/desktop.yml) | `package`, after `check`. Runs for every change, not only for tags. | `cargo install cargo-deb --locked`, `cargo build --release --workspace`, `po/compile.sh`, `cargo deb -p tetherd --no-build`, `lintian` (informational, never fails the job), `packaging/build-tarball.sh --no-build`, `packaging/tarball/test.sh`, `packaging/build-appimage.sh --no-build`, `packaging/appimage/check-appimage.sh --container`, and on a tag a build provenance attestation | artefacts `tether-deb`, `tether-tarball` and `tether-appimage` |
| [`desktop.yml`](https://github.com/tetheron/tetheron/blob/main/.github/workflows/desktop.yml) | `publish`, after `package`, on a tag | downloads the artefacts and attaches them | the `.deb`, the tarball, the AppImage and its `.zsync` file on the draft release |
| [`android.yml`](https://github.com/tetheron/tetheron/blob/main/.github/workflows/android.yml) | `release`, after `build`, on a tag | decodes the keystore, `./gradlew --no-daemon --stacktrace :app:assembleRelease`, copies the APK to `dist/tether-android-<version>.apk`, deletes the keystore, attests build provenance | artefact `tether-android-release` |
| [`android.yml`](https://github.com/tetheron/tetheron/blob/main/.github/workflows/android.yml) | `publish`, after `release` | downloads the artefact and attaches it | the APK on the draft release |
| [`release-checksums.yml`](https://github.com/tetheron/tetheron/blob/main/.github/workflows/release-checksums.yml) | `checksums`, after each run of the two workflows above for a tag, and by hand | `.github/scripts/release-checksums.sh`: downloads every file of the draft, writes `SHA256SUMS` over them and attaches it | `SHA256SUMS` on the draft release. It is complete after the later of the two workflows, in whichever order they finish. |

All jobs run on Ubuntu 24.04, so the package, the tarball and the AppImage
are built for `amd64` against the libraries of that release. The tarball's
programs therefore need glibc 2.39, GTK 4.14 and libadwaita 1.5 or newer
where they run. The AppImage brings GTK and libadwaita and needs glibc 2.39,
GLib 2.80 and GStreamer 1.24. The draft release has generated release
notes. Nothing is public until you publish the draft.

"Release checksums" is started by the end of another workflow
(`workflow_run`). GitHub takes such a workflow from the default branch, so
a change to it takes effect only after it is merged to `main`. It runs no
code from the tag.

The attestations say which workflow run built a file. To check one:

```sh
gh attestation verify Tetheron-<version>-x86_64.AppImage --repo tetheron/tetheron
```

If the secret `ANDROID_KEYSTORE_BASE64` is not set, the Android release job
prints a notice and skips the build. The draft then has no APK.

## Build the Debian package locally

Build, inspect and install the package as described in
[Build, run and install from source](build-and-run.md). Arguments you give to
`desktop/packaging/build-deb.sh` are passed on to `cargo deb`. After a change
to the systemd unit, reload and verify it:

```sh
systemctl --user daemon-reload
systemctl --user restart tetherd
systemd-analyze --user verify /usr/lib/systemd/user/tetherd.service
```

The package's metadata (dependencies, description, the list of installed
files) is in `[package.metadata.deb]` at the end of
`desktop/crates/tetherd/Cargo.toml`. When you add a file to the package,
add it to the `assets` list there, to the tarball (see the next section)
and to the table in
[`desktop/packaging/README.md`](https://github.com/tetheron/tetheron/blob/main/desktop/packaging/README.md).

## Build the AppImage locally

```sh
desktop/packaging/build-appimage.sh
```

The script runs `cargo build --release --workspace` and writes
`desktop/target/appimage/Tetheron-<version>-x86_64.AppImage` and its
`.zsync` file. With `--no-build` it packs the programs that are already in
`target/release/`. It needs `patchelf`, `glib-compile-schemas`, `curl`, and
GTK 4, libadwaita and the Adwaita icon theme on the build machine.

It downloads `appimagetool` and the AppImage runtime at the versions pinned
at the top of the script and stops when a file's SHA-256 is not the pinned
one. To move to a newer version, change the version and the hash together.
Take the hash from the release page of the tool and compare it with the
downloaded file.

Which libraries go into the file is decided by
`desktop/packaging/appimage/host-libraries.txt`: every library the programs
need is bundled unless a pattern there says the system provides it. After a
change to that list, or to the libraries the programs link to, run the
check in a bare Ubuntu 24.04. It needs docker or podman:

```sh
desktop/packaging/appimage/check-appimage.sh --container \
  desktop/target/appimage/Tetheron-<version>-x86_64.AppImage
```

The entry point of the AppImage is `desktop/packaging/appimage/AppRun`. It
chooses the program, and it holds the set-up for the user (`--install`,
`--uninstall`) and for root (`--install-system`). To try the set-up without
touching your own session, give it a scratch home and a scratch root.
With `TETHERON_APPIMAGE_TEST_ROOT` set it calls neither `systemctl` nor the
session bus:

```sh
HOME=/tmp/appimage-home TETHERON_APPIMAGE_TEST_ROOT=/tmp/appimage-root \
  desktop/target/appimage/Tetheron-<version>-x86_64.AppImage --install
```

When you add a file to the Debian package, add it to `build-appimage.sh`
as well.

## Build the tarball locally

```sh
desktop/packaging/build-tarball.sh
```

The script runs `cargo build --release --workspace` and writes
`desktop/target/tarball/tether-<version>-linux-<arch>.tar.gz`. With
`--no-build` it packs the programs that are already in `target/release/`.
It fails when `install.sh` lists a file that is not in the tarball.

The list of installed files is the function `payload` in
`desktop/packaging/tarball/install.sh`. When you add a file to the Debian
package, add it there and to `build-tarball.sh` as well. The package lists
for Fedora and Arch Linux are at the top of `install.sh`. The same lists are
in `README.md`, in `desktop/packaging/tarball/README.md` and in
[Install Tetheron on Linux](../how-to/install-desktop.md). The package
names that the programs show in their hints are in
`desktop/crates/tether-distro/src/lib.rs`.

To try the script without touching the system, unpack the tarball and stage
an installation:

```sh
DESTDIR=/tmp/tether-stage ./install.sh
DESTDIR=/tmp/tether-stage ./install.sh --uninstall
```

## Sign the APK

`android/app/build.gradle.kts` signs the release build when it finds a
keystore, and builds an unsigned release APK when it does not. It reads four
values, each from an environment variable first and from
`android/keystore.properties` second:

| Value | Environment variable | Key in `keystore.properties` |
|---|---|---|
| Path of the keystore file | `TETHER_KEYSTORE_PATH` | `storeFile` |
| Keystore password | `TETHER_KEYSTORE_PASSWORD` | `storePassword` |
| Key alias | `TETHER_KEY_ALIAS` | `keyAlias` |
| Key password | `TETHER_KEY_PASSWORD` | `keyPassword` |

> [!WARNING]
> Never commit a keystore or `keystore.properties`. The repository's
> `.gitignore` excludes `*.jks`, `*.keystore` and `keystore.properties`.
> An APK signed with a different key cannot update an installed app, so a
> lost key cannot be replaced.

### In CI

The release job expects four repository secrets:

| Secret | Contents |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | the keystore file, base64-encoded |
| `ANDROID_KEYSTORE_PASSWORD` | the keystore password |
| `ANDROID_KEY_ALIAS` | the key alias |
| `ANDROID_KEY_PASSWORD` | the key password |

The job decodes the keystore into the runner's temporary directory, passes
the values to Gradle through the `TETHER_*` environment variables, and
removes the file when it ends.

### On your machine

1. Create `android/keystore.properties`:

   ```properties
   storeFile=<path to the keystore file>
   storePassword=<keystore password>
   keyAlias=<key alias>
   keyPassword=<key password>
   ```

   Use an absolute path for `storeFile`. Alternatively, export the four
   `TETHER_*` variables in the shell that runs Gradle.

2. Build:

   ```sh
   cd android
   ./gradlew :app:assembleRelease
   ```

   The APK is written to `android/app/build/outputs/apk/release/`.

The release build is minified with R8. A debug build and a release build are
signed with different keys, so one must be uninstalled before the other can
be installed, and the phone must then be paired again.

A fork that publishes its own builds uses its own key. Its APK cannot
replace an installed APK that was signed with the project key.
