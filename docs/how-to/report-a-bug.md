# Report a bug

This guide collects what a maintainer needs to reproduce a problem, removes
personal data from it, and files the issue.

> [!IMPORTANT]
> Do not file a security problem in the public tracker. Anything that could
> let someone read or inject phone data, pair without consent, or run code on
> either device goes through the private process in
> [`SECURITY.md`](https://github.com/Manas-salian/tether/blob/main/SECURITY.md):
> on the repository page, **Security → Report a vulnerability**.

## Before you begin

- Look for the symptom in [Troubleshoot](troubleshoot.md).
- Check that both devices run the latest release. Fixes are made for the
  latest release only.
- Search the
  [existing issues](https://github.com/Manas-salian/tether/issues) for the
  same problem.

## Collect the versions

1. The desktop package:

   ```sh
   tether-cli --version
   ```

2. The phone app: open Tether on the phone, tap the **Settings** icon and
   read the last line of the screen. The phone's **Settings → Apps → Tether**
   shows the same version.

Both should be the same release.

## Describe the two devices

1. The desktop: distribution and version, desktop environment, and session
   type. The session type is printed by:

   ```sh
   echo $XDG_SESSION_TYPE
   ```

   The answer is `x11` or `wayland`. Several features behave differently on
   the two.

2. The phone: model, Android version and the manufacturer's version of
   Android (for example One UI and its version). Find them in the phone's
   **Settings → About phone**.

## Collect the daemon's log

The daemon writes its log to the journal of your user session.

1. Reproduce the problem and note the time.

2. Save the log of the last ten minutes to a file:

   ```sh
   journalctl --user -u tetherd.service --since "10 minutes ago" > tetherd.log
   ```

   Change the time span so that it covers the moment of the problem.

If the problem is in the desktop app's window and not in the daemon, also
capture the app's own log. Quit Tether (**Quit** in the main menu or the tray
menu) and start it from a terminal:

```sh
RUST_LOG=tether=debug tether 2> tether-app.log
```

Reproduce the problem, then quit the app again.

## Collect the phone's log

The phone app has no log export yet. Its log can be read from the desktop
over adb, which needs USB debugging or Wireless debugging switched on on the
phone; [Set up the enhanced tier](set-up-enhanced-tier.md) shows how to switch
them on. If you have not set this up, leave the phone's log out and say so in
the issue.

1. Connect the phone so that `adb devices` lists it.

2. Reproduce the problem, then save Tether's lines of the phone's log:

   ```sh
   adb logcat -d -v time | grep -E "Tether\." > tether-phone.log
   ```

## Remove personal data

Read the logs before you share them. Tether keeps message text out of its
logs at the normal level, but names and identifiers do appear.

Open each file in a text editor and replace:

- names of people and of your devices,
- phone numbers and e-mail addresses,
- text of messages and notifications, if any is present,
- device ids (64 hexadecimal characters, usually shortened to the first
  eight) and adb serial numbers,
- IP addresses, Wi-Fi network names and Bluetooth addresses,
- file names and paths that reveal something about you.

Replace each value with a placeholder such as `<phone-number-1>`, and use the
same placeholder for the same value throughout, so that the log can still be
followed.

Do the same for screenshots: crop or blur names, numbers, messages, photos
and notifications.

> [!WARNING]
> Do not attach `~/.local/share/tether/identity.key` or any other file from
> Tether's data directory. The key is this desktop's identity.

## File the issue

1. Open a
   [new issue](https://github.com/Manas-salian/tether/issues/new/choose)
   and choose **Bug report**.

2. Fill in the form:

   | Field | What to enter |
   |---|---|
   | **What happened** | What you did, what you expected, and what happened instead |
   | **Steps to reproduce** | Numbered steps from a known state, such as "phone paired and connected" |
   | **Area** | The feature the problem belongs to |
   | **Tether versions** | Both versions from above |
   | **Desktop** | Distribution, desktop environment, X11 or Wayland |
   | **Phone** | Model, Android version, manufacturer's version |
   | **Logs** | The cleaned logs |

3. Say how often the problem occurs: every time, sometimes, or once.

4. Submit the issue.

## Ask a question or propose a feature instead

- For a question about how to do something, or an idea you want to talk
  through, use the
  [discussions](https://github.com/Manas-salian/tether/discussions).
- For a missing feature, check
  [Features and Phone Link parity](../reference/feature-parity.md) and the
  [roadmap](../roadmap.md) first. If it is not planned, choose **Feature
  request** in the same place as the bug report.
