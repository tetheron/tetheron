# Package and release

This page is for maintainers. It shows how to cut a release of Tether, how
to build the Debian package and a signed APK on your own machine, and what
is planned for distribution beyond GitHub releases.

A release consists of two files with the same version number, attached to
one GitHub release:

| Asset | Built from |
|---|---|
| `tether_<version>-1_amd64.deb` | the `desktop/` workspace: `tetherd`, `tether` and `tether-cli` in one package |
| `tether-android-<version>.apk` | `android/`, signed with the project key |
| `SHA256SUMS` | checksums of both files |

Versions follow [Semantic Versioning](https://semver.org/). Before 1.0 a
minor bump marks a feature release and may extend the wire protocol
additively.

## Before you begin

You need:

- push access to the repository and the
  [GitHub CLI](https://cli.github.com/) (`gh`), signed in;
- the signing secrets set in the repository (see
  [Sign the APK](#sign-the-apk));
- a tree on `main` in which every feature that ships is documented and
  listed under "Unreleased" in `CHANGELOG.md`.

## Cut a release

1. Bump the version in two files:

   | File | Field |
   |---|---|
   | `desktop/Cargo.toml` | `version` under `[workspace.package]`; all five crates inherit it |
   | `android/app/build.gradle.kts` | `versionName` (the same string) and `versionCode` (an integer that increases by one with every release) |

   Build the desktop workspace once so that `desktop/Cargo.lock` picks up
   the new version, and commit the lock file with the bump.

2. Update
   [`CHANGELOG.md`](https://github.com/Manas-salian/tether/blob/main/CHANGELOG.md):
   rename the "Unreleased" section to `## [<version>] - <YYYY-MM-DD>`, start
   a new empty "Unreleased" section if work continues, and add the compare
   link at the end of the file:

   ```markdown
   [<version>]: https://github.com/Manas-salian/tether/compare/v<previous>...v<version>
   ```

   List what was not verified on a real phone under "Known limitations" or
   "Notes".

3. Update the pages that name the current release: the status line and the
   "Available now" column in
   [`README.md`](https://github.com/Manas-salian/tether/blob/main/README.md),
   the status of the shipped rows in
   [Features and Phone Link parity](../reference/feature-parity.md), and the
   milestone's status paragraph in the [roadmap](../roadmap.md).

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

7. Wait for the tag's workflows. They create a **draft** release for the tag
   and attach the assets to it (see [What CI builds](#what-ci-builds)).

8. Regenerate `SHA256SUMS`. The file that CI attaches lists only the APK.
   Download both assets from the draft release into an empty directory,
   then run there:

   ```sh
   sha256sum tether-android-<version>.apk tether_<version>-1_amd64.deb > SHA256SUMS
   gh release upload v<version> SHA256SUMS --clobber
   ```

9. Check the draft: both assets are present, the APK is signed with the
   project key (signer certificate SHA-256
   `dd87db65274499ba7aab364bce0bf70662dca61de6e2119ba4f97b56288c57cf`), and
   the `.deb` installs on a clean supported system.

10. Publish. Replace the placeholders with the title and a file that holds
    the release notes:

    ```sh
    gh release edit v<version> --title "<title>" --notes-file <file> --draft=false --latest
    ```

## What CI builds

Pushing a tag that matches `v*` runs the normal checks and then one release
job in each workflow.

| Workflow | Job | Steps | Result |
|---|---|---|---|
| [`desktop.yml`](https://github.com/Manas-salian/tether/blob/main/.github/workflows/desktop.yml) | `deb`, after `check` | `cargo install cargo-deb --locked`, `cargo build --release --workspace`, `cargo deb -p tetherd --no-build`, `lintian` (informational, never fails the job) | `desktop/target/debian/*.deb` as artefact `tether-deb` and attached to the draft release |
| [`android.yml`](https://github.com/Manas-salian/tether/blob/main/.github/workflows/android.yml) | `release`, after `build` | decodes the keystore, `./gradlew --no-daemon --stacktrace :app:assembleRelease`, copies the APK to `dist/tether-android-<version>.apk`, writes `SHA256SUMS` for it, deletes the keystore | both files as artefact `tether-android-release` and attached to the draft release |

Both jobs run on Ubuntu 24.04, so the package is built for `amd64` against
the libraries of that release. Both attach to a draft release with
generated release notes; nothing is public until you publish the draft.

If the secret `ANDROID_KEYSTORE_BASE64` is not set, the Android release job
prints a notice and skips the build. The draft then has no APK.

## Build the Debian package locally

1. Install the build dependencies and `cargo-deb`:

   ```sh
   sudo apt install libgtk-4-dev libadwaita-1-dev libdbus-1-dev pkg-config build-essential \
     libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev
   cargo install cargo-deb
   ```

2. Run the build script from the repository root:

   ```sh
   desktop/packaging/build-deb.sh
   ```

   It runs `cargo build --release --workspace` and then
   `cargo deb -p tetherd --no-build`. Arguments you add are passed on to
   `cargo deb`. The package is written to
   `desktop/target/debian/tether_<version>-1_<arch>.deb`.

3. Inspect the package:

   ```sh
   lintian desktop/target/debian/tether_*.deb
   dpkg-deb -c desktop/target/debian/tether_*.deb
   ```

4. Install it and restart the daemon:

   ```sh
   sudo apt install ./desktop/target/debian/tether_*.deb
   systemctl --user daemon-reload
   systemctl --user restart tetherd
   ```

   After installation you can verify the unit with
   `systemd-analyze --user verify /usr/lib/systemd/user/tetherd.service`.

There is one package because every user wants the daemon, the app and the
command-line tool together. Its metadata (dependencies, description, the
list of installed files) is in `[package.metadata.deb]` at the end of
`desktop/crates/tetherd/Cargo.toml`. When you add a file to the package,
add it to the `assets` list there and to the table in
[`desktop/packaging/README.md`](https://github.com/Manas-salian/tether/blob/main/desktop/packaging/README.md).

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
> Keep the keystore and its passwords outside the repository and keep a
> backup: an APK signed with a different key cannot update an installed
> Tether.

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

The release build is minified with R8. A debug build and a release build
are signed with different keys: one must be uninstalled before the other
can be installed, and the phone must then be paired again.

A fork that publishes its own builds uses its own key. Its APK cannot
replace an installed APK that was signed with the project key.

## Planned distribution

> [!NOTE]
> Nothing in this section exists yet. The current release channel is the
> GitHub releases page.

| Channel | Planned for | State of the plan |
|---|---|---|
| apt repository | Milestone 6 | A static, signed repository built with `reprepro` or `aptly` and served over HTTPS, so that `apt install tether` receives updates. The tool is not chosen. A release job would add the `.deb` from the tag build, sign with an archive key and push the tree to the host. The public key, its fingerprint and the `sources.list` line would be published in the README. |
| F-Droid repository | Milestone 6 | Tether's own repository for the APK, with automated signing ([ADR-0008](../adr/0008-distribution.md)). Tether is not and will not be on Google Play. |
| Flatpak | Milestone 5 | Application id `org.tether.Tether` on the `org.gnome.Platform` runtime with network, Wayland and X11, audio, Bluetooth, BlueZ, notification and Avahi access, all devices, and a bundled `adb`. How the daemon runs inside a sandbox is an open question. |

The sketches for both apt tools and the Flatpak permissions are in
[`desktop/packaging/README.md`](https://github.com/Manas-salian/tether/blob/main/desktop/packaging/README.md);
the milestones are in the [roadmap](../roadmap.md).
