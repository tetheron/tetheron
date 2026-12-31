# Set up a development environment

This page lists what to install to build and test Tetheron on Ubuntu 24.04,
Linux Mint 22 or a later release of either. Set up only the parts you work on:
the desktop side builds without the Android toolchain, and the Android app
builds without Rust. For a guided first run, follow the
[tutorial](first-build.md).

## Set up the Linux toolchain

1. Install the libraries and plug-ins that the desktop workspace builds and
   tests against. CI installs the same list
   ([`desktop.yml`](https://github.com/tetheron/tetheron/blob/main/.github/workflows/desktop.yml)):

   ```sh
   sudo apt install \
     libgtk-4-dev libadwaita-1-dev libdbus-1-dev pkg-config build-essential \
     libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
     gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
     gstreamer1.0-libav gstreamer1.0-gl
   ```

   | Packages | Needed for |
   |---|---|
   | `libgtk-4-dev`, `libadwaita-1-dev` (1.5 or newer) | the GTK app |
   | `libdbus-1-dev`, `pkg-config`, `build-essential` | every crate |
   | `libgstreamer1.0-dev`, `libgstreamer-plugins-base1.0-dev` | the mirror window of the app (feature `mirror`) and phone audio and webcam in the daemon (features `audio`, `webcam`) |
   | `gstreamer1.0-plugins-base`, `-good`, `-bad`, `-libav`, `-gl` | running the mirror window and phone audio. The decoder tests skip a decoder that is not installed |

   On Fedora, the same libraries are in `gtk4-devel libadwaita-devel
   dbus-devel gcc pkgconf-pkg-config gstreamer1-devel
   gstreamer1-plugins-base-devel`. On Arch Linux they are in `base-devel
   gtk4 libadwaita dbus gstreamer gst-plugins-base`. The run-time plug-ins
   are the ones in [Install Tetheron on Linux](../how-to/install-desktop.md).
   CI builds on Ubuntu only.

   You do not need `protoc`. The Rust build compiles the `.proto` files with
   `protox`.

2. Install Rust with [rustup](https://rustup.rs/). The minimum supported
   version is the `rust-version` in
   [`desktop/Cargo.toml`](https://github.com/tetheron/tetheron/blob/main/desktop/Cargo.toml),
   currently 1.85. CI builds with the latest stable release, so a lint that
   is new there can fail CI although your older toolchain accepts the code.
   Nightly features are not used.

3. Add the two components that CI runs:

   ```sh
   rustup component add rustfmt clippy
   ```

4. Build and test the workspace:

   ```sh
   cd desktop
   cargo build --workspace
   cargo test --workspace
   ```

### Programs the daemon uses at run time

The daemon builds without these, and reports the features that need them as
unavailable. The Debian package depends on or recommends them.

| Program or package | Used for |
|---|---|
| `avahi-daemon` | mDNS discovery. Without it the daemon falls back to UDP beacons and manual addresses |
| `adb`, version 34.0.0 or newer | the enhanced tier |
| `pw-dump`, `pw-link`, `pw-metadata`, `pipewire` (package `pipewire-bin`), `wpctl` (package `wireplumber`), `libspa-0.2-bluetooth`, `bluez` | call audio on the PC |
| `xclip` (X11) or `wl-copy` (Wayland) | setting the desktop clipboard while the GTK app is not running |
| `wmctrl` | keeping the call banner and "stay on top" windows above others on X11 |
| `v4l2loopback-dkms`, `v4l2loopback-utils` | phone as webcam |

### Optional tools

To build the Debian package, install cargo-deb. Add `lintian`
(`sudo apt install lintian`) to lint the package as CI does.

```sh
cargo install cargo-deb --locked
```

To preview this documentation, install the mdBook version that CI uses (see
[Write documentation](writing-documentation.md)):

```sh
cargo install mdbook --locked --version 0.5.4
```

## Set up the Android toolchain

You need this only to build the Android app or to run its unit tests.

1. Install a JDK. CI builds with JDK 21 (Eclipse Temurin). JDK 17 also works,
   because the app is compiled for Java 17. Check with `java -version`.

2. Install the Android SDK packages that the build uses: platform 37.2, build
   tools 36.0.0 and the platform tools (which contain `adb`). With the SDK's
   `sdkmanager`:

   ```sh
   sdkmanager --sdk_root=$HOME/Android/Sdk \
     "platforms;android-37.2" "build-tools;36.0.0" platform-tools
   ```

3. Tell Gradle where the SDK is. Either set `ANDROID_HOME` to the SDK
   directory, or create `android/local.properties` (git ignores the file),
   with your user name in place of `<you>`:

   ```text
   sdk.dir=/home/<you>/Android/Sdk
   ```

4. Run the unit tests and build the debug APK:

   ```sh
   cd android
   ./gradlew :app:testDebugUnitTest :app:assembleDebug
   ```

   The wrapper downloads the Gradle version the project uses (8.11.1) on the
   first run.

Android Studio is optional. CI runs the command-line build above
([`android.yml`](https://github.com/tetheron/tetheron/blob/main/.github/workflows/android.yml)).
The Wire Gradle plug-in generates the Kotlin classes for the protocol from
`proto/` at build time.

## Prepare a phone for testing

The app needs Android 14 or newer (`minSdk = 34`).

1. On the phone, turn on Developer options: open **Settings**, then **About
   phone**, then **Software information**, tap **Build number** seven times
   and enter your PIN. These are the names on Samsung phones. Other phones
   name them slightly differently.
2. In **Settings**, open **Developer options** and turn on **USB debugging**.
3. Connect the phone with a USB cable. The phone asks whether to allow USB
   debugging from this computer. Tick **Always allow from this computer** and
   accept. The authorisation can be lost after the cable is replugged or
   debugging is toggled. Accept the prompt again when that happens.
4. Check that adb lists the phone as `device` (`unauthorized` means the prompt
   was not accepted):

   ```sh
   adb devices
   ```

5. Install the app as described in
   [Build, run and install from source](build-and-run.md).

Some features need permissions that can only be given over adb. The enhanced
tier set-up applies them for you. The list is in
[Android permissions and grants](../reference/android-permissions.md).

> [!WARNING]
> A test phone is often the phone you use every day. Before you run any test
> that captures the screen, audio, the clipboard or the camera, read
> "Test against a real phone" in [Test your changes](testing.md).

Without a spare phone you can still work on most of the desktop side: the GTK
app has a fake daemon and the daemon has a fake phone, both described in
[Test your changes](testing.md).

## Editors

The repository ships no editor or IDE configuration, and git ignores `.idea/`
and `.vscode/`. The tools define the formatting: `cargo fmt` for Rust and the
official Kotlin style (`kotlin.code.style=official`) for Kotlin. See
[Code style](code-style.md).
