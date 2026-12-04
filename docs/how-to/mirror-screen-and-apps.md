# Mirror the screen and open phone apps

This guide shows how to use the phone's screen in a window on the desktop,
open single phone apps in windows of their own, pin them to the desktop's
app menu, and play the phone's audio on the desktop.

All of this needs the enhanced tier. If the row in the group **Phone screen**
on the phone's **Overview** tab does not read **Phone screen is ready**,
[set up the enhanced tier](set-up-enhanced-tier.md) first.

What has been tested: the phone screen with mouse and keyboard was used by
hand on a Samsung Galaxy A55, over USB and over Wi-Fi, on an X11 desktop with
an NVIDIA graphics card. The **Apps** tab, pinning and phone audio playback
passed automated tests and tests of the helper on that phone, but have not
yet been tested by hand from the app. Wayland is untested.

## Open the phone screen

1. In the Tether app, select the phone.
2. On the **Overview** tab, press **Open** in the group **Phone screen**.

A window with the phone's name opens and shows the screen. The header bar
shows the size of the picture in pixels.

![The phone screen window](../images/desktop/mirror-window.png)

Close the window to stop. If the connection is lost, the window says why and
offers **Reconnect**.

From the command line:

```sh
tether-cli mirror <id>
```

Replace `<id>` with the device id, or a unique prefix of it, from
`tether-cli devices`. The command starts the Tether app with only that
window, or asks a running Tether app to open it. It refuses unless the
enhanced tier is ready.

## Use the mouse and the keyboard

| Input | Effect on the phone |
|---|---|
| Left click | Tap |
| Left button held and moved | Swipe or drag |
| Right click | Back |
| Middle click | Home |
| Wheel | Scroll, vertically and horizontally |
| "Back" side button of the mouse | Back |
| "Forward" side button of the mouse | Recent apps |
| Typing | Text goes to the focused field on the phone, through the desktop's input method, so dead keys and compose sequences work |
| Keys with `Ctrl`, and keys such as arrows, `Enter`, `Tab`, `Esc`, `F1` to `F12` | Sent as key presses, so shortcuts inside Android apps such as `Ctrl+C` and `Ctrl+A` work |
| Volume and media keys of the keyboard | Sent to the phone |

The header bar has buttons for **Back**, **Home** and **Recent apps**.

The window keeps these shortcuts for itself:

| Shortcut | Action |
|---|---|
| `Alt+H` | Home |
| `Alt+B` or `Alt+Backspace` | Back |
| `Alt+S` | Recent apps |
| `Alt+M` | Menu key |
| `Alt+P` | Power button |
| `Alt+Up`, `Alt+Down` | Volume up, volume down |
| `Alt+O` | Switch the phone's own screen off or on |
| `Alt+W` | Fit the window to the picture |
| `Alt+F` or `F11` | Full screen |
| `Ctrl+V` | Paste the desktop's clipboard on the phone |
| `Ctrl+Shift+V` | Type the desktop's clipboard as text |

`Ctrl+V` sets the phone's clipboard to the desktop's text and pastes it.
`Ctrl+Shift+V` types the text instead, for fields that refuse a paste. Both
are also in the window's menu as **Paste the clipboard** and
**Type the clipboard as text**.

Shortcuts with the `Super` key are left to the desktop.

## Switch the phone's screen off while mirroring

The phone's own screen can stay dark while its picture is shown on the
desktop.

- In the phone screen window, press the toggle button at the right of the
  header bar (tooltip **Turn the phone's own screen off while it is shown
  here**), or press `Alt+O`.
- To start every phone screen window that way, open **Preferences** in the
  Tether app and switch on
  **Turn the phone's screen off while it is shown here** in the group
  **Phone screen**.
- From the command line: `tether-cli mirror <id> --screen-off`.

The phone's screen comes back when the window closes. The button is missing
on a phone whose Android build does not support it.

While a phone screen window is open, the phone does not go to sleep.

## Rotate the phone

When the phone rotates, the stream restarts with the new shape and the window
resizes to fit it. A maximised or full-screen window keeps its size and shows
the picture with bars. To bring a window back to the picture's shape, choose
**Fit the window to the screen** in its menu or press `Alt+W`.

Physical rotation of the phone has not yet been checked by hand.

## Open a phone app in its own window

An app window shows one app on a separate, invisible display of the phone.
The phone's own screen stays free.

1. Select the phone and open the **Apps** tab.
2. Find the app. Type in **Search apps** to filter by name or package. Switch
   on **System apps** to include the apps that came with the phone.
3. Click the app.

![The Apps tab with the phone's apps](../images/desktop/apps.png)

The app opens in a window titled with its name. Mouse and keyboard work as in
the phone screen window, with these differences:

- The header bar has **Back** and a paste button only. Home, Recent apps and
  Power are not sent to an app window.
- The phone's on-screen keyboard does not appear. Type on the desktop
  keyboard, or paste with `Ctrl+V`.

To open the app on the phone's own screen instead, right-click it on the
**Apps** tab and choose **Open on the phone screen**, or choose the same
entry in the app window's menu.

Things to know:

- Closing the window closes the app on that display. There is no option to
  keep it running on the phone.
- When the app is closed on the phone, the window closes.
- Up to eight windows can be open for one phone, the phone screen included.
- Apps opened this way appear in the phone's Recents.
- Protected screens stay black.

From the command line:

```sh
tether-cli apps <id>
tether-cli app <id> <package>
```

`apps` lists package names and labels; add `--system` to include preinstalled
apps. `app` opens the window for one package name from that list.

## Change the size of an app window

Resize the window as usual. After a moment the phone changes the size of the
app's display to match, and the app lays itself out again. One unit of the
app's layout is one pixel of the desktop, so text is about as large as text
on the desktop.

The window's menu has **Window size** with three presets:

| Preset | Size of the app area |
|---|---|
| **Phone** | 450 × 800 |
| **Tablet** | 960 × 720 |
| **Wide** | 1280 × 720 |

A new app window opens at the **Phone** size. Tether remembers the last size
of each app's window.

**Full screen** and **Stay on top** are in the same menu. **Stay on top**
works on X11 only and needs the `wmctrl` program.

## Pin an app to the desktop

1. On the **Apps** tab, right-click the app.
2. Choose **Pin to desktop**.

The app gets an entry in the desktop's app menu, with its own icon and the
phone's name in its description. Starting it opens the app's window; the
phone must be connected and the enhanced tier ready. Pinned apps are listed
first on the **Apps** tab and carry a pin mark.

To remove the entry, right-click the app and choose **Unpin**.

The entry is a `.desktop` file in your user's applications directory; see
[Configuration and files](../reference/configuration.md).

## Play the phone's audio on the desktop

1. Select the phone and open the **Overview** tab.
2. In the group **Phone screen**, switch on
   **Play phone audio on this PC**.

The line under the switch says what is happening: for example
**Playing here; the phone itself is silent.** or
**Playing here and on the phone.**, depending on how the phone lets its sound
be captured. The same switch is in the menu of every phone screen and app
window. The sound appears in the desktop's volume mixer as a stream named
"Tether:" followed by the phone's name.

Things to know:

- The audio does not need an open window.
- It pauses while a call exists on the phone, ringing included, and resumes
  afterwards.
- Depending on the capture method, ringtones, alarms, notification sounds
  and calls stay on the phone, and a few apps do not allow their sound to be
  passed on.
- `phone_audio_source` chooses the capture method; see
  [Configuration and files](../reference/configuration.md).

From the command line:

```sh
tether-cli phone-audio <id> on
tether-cli phone-audio <id> off
tether-cli phone-audio <id>
```

Without `on` or `off` the command prints the state.

## If something does not work

| What you see | Remedy |
|---|---|
| A banner in the window says that a video parser or decoder is not installed, or **The video cannot be shown** | Install the package the banner names. The Tether `.deb` recommends `gstreamer1.0-plugins-bad` and `gstreamer1.0-libav` for this. |
| The picture is garbled or missing | Open **Preferences** and switch on **Decode video without the graphics card** in the group **Phone screen**, then open the window again. |
| **This phone cannot show apps in their own windows.** | The phone's Android build cannot create extra displays for the helper. Use **Open on the phone screen**. |
| A banner on the **Apps** tab asks for the set-up | The enhanced tier is not set up or not ready. See [Set up the enhanced tier](set-up-enhanced-tier.md). |
| The window ends with **Reconnect** greyed out | The helper is not running. Check the row in the group **Phone screen** on the **Overview** tab. |

Every option of the commands used here is listed in
[Command-line tools](../reference/cli.md). How the stream works is described
in
[About screen mirroring, app windows and the webcam](../explanation/screen-mirroring.md).
