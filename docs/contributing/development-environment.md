# Set up a development environment

This page lists what to install to build and test every part of Tether on
Ubuntu 24.04, Linux Mint 22 or a later release of either. Set up only the
parts you work on: the desktop side builds without the Android toolchain, and
the Android app builds without Rust.

If you want a guided first run instead of a list, follow the
[tutorial](first-build.md).

## Set up the Linux toolchain

1. Install the libraries and plug-ins that the desktop workspace builds and
   tests against. This is the list that CI installs
   ([`desktop.yml`](https://github.com/Manas-salian/tether/blob/main/.github/workflows/desktop.yml)):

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
   | `gstreamer1.0-plugins-base`, `-good`, `-bad`, `-libav`, `-gl` | running the mirror window and phone audio; the decoder tests skip a decoder that is not installed |

   You do not need `protoc`. The Rust build compiles the `.proto` files with
   `protox`.

2. Install Rust with [rustup](https://rustup.rs/). The minimum supported
   version is the `rust-version` in
   [`desktop/Cargo.toml`](https://github.com/Manas-salian/tether/blob/main/desktop/Cargo.toml),
   currently 1.85. CI builds with the latest stable release, so a lint that
   is new in the latest stable can fail CI although your older toolchain
   accepts the code. Nightly features are not used.

3. Add the two components that CI runs:

   ```sh
   rustup component add rustfmt clippy
   ```

4. Check the set-up by building and testing the workspace:

   ```sh
   cd desktop
   cargo build --workspace
   cargo test --workspace
   ```

### Programs the daemon uses at run time

The daemon builds without these, but the features that need them report
themselves as unavailable. The Debian package depends on or recommends them,
so a computer with Tether installed already has most of them.

| Program or package | Used for |
|---|---|
| `avahi-daemon` | mDNS discovery; without it the daemon falls back to UDP beacons and manual addresses |
| `adb`, version 34.0.0 or newer | the enhanced tier |
| `pw-dump`, `pw-link`, `pw-metadata`, `pipewire` (package `pipewire-bin`), `wpctl` (package `wireplumber`), `libspa-0.2-bluetooth`, `bluez` | call audio on the PC |
| `xclip` (X11) or `wl-copy` (Wayland) | setting the desktop clipboard while the GTK app is not running |
| `wmctrl` | keeping the call banner and "stay on top" windows above others on X11 |
| `v4l2loopback-dkms`, `v4l2loopback-utils` | phone as webcam |

### Optional tools

- **cargo-deb**, to build the Debian package:

  ```sh
  cargo install cargo-deb --locked
  ```

  Add `lintian` (`sudo apt install lintian`) if you want to lint the package
  as CI does.

- **mdBook**, to preview this documentation. Use the version that CI uses:

  ```sh
  cargo install mdbook --locked --version 0.5.4
  ```

  See [Write documentation](writing-documentation.md).

## Set up the Android toolchain

You need this only to build the Android app or to run its unit tests.

1. Install a JDK. CI builds with JDK 21 (Eclipse Temurin); JDK 17 also works,
   because the app is compiled for Java 17. Check with `java -version`.

2. Install the Android SDK packages that the build uses: platform 35, build
   tools 35.0.0 and the platform tools (which contain `adb`). With the SDK's
   `sdkmanager`:

   ```sh
   sdkmanager --sdk_root=$HOME/Android/Sdk \
     "platforms;android-35" "build-tools;35.0.0" platform-tools
   ```

3. Tell Gradle where the SDK is. Either set `ANDROID_HOME` to the SDK
   directory, or create `android/local.properties` (the file is ignored by
   git):

   ```text
   sdk.dir=/home/<you>/Android/Sdk
   ```

   Replace `<you>` with your user name.

4. Check the set-up by running the unit tests and building the debug APK:

   ```sh
   cd android
   ./gradlew :app:testDebugUnitTest :app:assembleDebug
   ```

   You do not need to install Gradle. The wrapper downloads the version the
   project uses (8.11.1) on the first run.

Android Studio is optional. The command-line build above is what CI runs
([`android.yml`](https://github.com/Manas-salian/tether/blob/main/.github/workflows/android.yml)).

The Kotlin classes for the protocol are generated from `proto/` at build time
by the Wire Gradle plug-in. There is nothing to install for that.

## Prepare a phone for testing

The app needs Android 14 or newer (`minSdk = 34`).

1. On the phone, turn on Developer options: open **Settings**, then **About
   phone**, then **Software information**, and tap **Build number** seven
   times, then enter your PIN. These are the names on Samsung phones; other
   phones name them slightly differently.
2. In **Settings**, open **Developer options** and turn on **USB debugging**.
3. Connect the phone with a USB cable. The phone asks whether to allow USB
   debugging from this computer. Tick **Always allow from this computer** and
   accept. If the authorisation is lost later (it can be, after the cable is
   replugged or debugging is toggled), accept the prompt again.
4. Check that adb sees the phone as `device`, not `unauthorized`:

   ```sh
   adb devices
   ```

5. Install the app as described in
   [Build, run and install from source](build-and-run.md).

Some features need permissions that can only be given over adb. The enhanced
tier set-up applies them for you; the list is in
[Android permissions and grants](../reference/android-permissions.md).

> [!WARNING]
> A test phone is often the phone you use every day. Before you run any test
> that captures the screen, audio, the clipboard or the camera, read
> "Testing against a real phone" in [Test your changes](testing.md).

If you have no spare phone, you can still work on most of the desktop side:
the GTK app has a fake daemon and the daemon has a fake phone. Both are
described in [Test your changes](testing.md).

## Editors

The repository does not ship editor or IDE configuration, and `.idea/` and
`.vscode/` are ignored by git. Formatting is defined by the tools, not by an
editor: `cargo fmt` for Rust and the official Kotlin style
(`kotlin.code.style=official`) for Kotlin. See [Code style](code-style.md).
