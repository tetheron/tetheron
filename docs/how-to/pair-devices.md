# Pair and unpair devices

This guide pairs a phone with a desktop in three ways: by QR code, by
comparing a six-digit code, and from the command line. It also shows how to
disconnect for a while, how to unpair, and how to pair again.

Pairing is done once per phone and desktop. Afterwards the two devices
recognise each other by their keys and connect by themselves.
[Security model](../explanation/security-model.md) explains what pairing
protects against.

## Before you begin

- Tether is installed on both devices and the daemon is running on the
  desktop: see [Install Tether on Linux](install-desktop.md) and
  [Install Tether on Android](install-android.md).
- Both devices are on the same network. If they are not, or they do not find
  each other, see [Connect across networks](connect-across-networks.md).
- On the phone, the pairing screen is **Find your PC** at the end of the
  set-up wizard. Later, tap **Add PC** on the home screen of the phone app to
  reach the same screen, which is then titled **Add a PC**.

## Pair by QR code

The QR code carries the desktop's addresses and a single-use secret. The
phone proves that it has read the secret, so there is no code to compare.
This is the quickest way, and it works even when the devices do not discover
each other.

1. On the desktop, open Tether and click **Add device** (the **+** button in
   the sidebar), then **Show pairing QR…**. With no device in the list, the
   **Show pairing QR…** button is in the middle of the window.

   The **Pair by QR** dialog shows the code. It is valid for five minutes.
   **New code** creates a fresh one; the previous one stops working.

   ![The Pair by QR dialog on the desktop](../images/desktop/pairing-qr.png)

2. On the phone, tap **Scan QR** and point the camera at the code. Allow the
   camera permission if Android asks.

   ![The phone scanning the pairing QR code](../images/android/pairing-qr-scan.svg)

3. The phone shows **Paired with** and the desktop's name. Tap **Continue**.
   The desktop closes the dialog and shows the same message.

4. Complete the companion device step on the phone: see
   [Grant Android permissions](set-up-android-permissions.md).

If the phone says **The PC rejected the QR code (it may have expired)**,
click **New code** on the desktop and scan again.

## Pair by six-digit code

Both devices show a six-digit code that is derived from their keys. You
compare the two and confirm on both. Either device can start.

To start on the phone:

1. Wait for the desktop to appear under **Nearby PCs** and tap **Pair** next
   to it.

To start on the desktop:

1. Open the Tether app on the phone, so that the desktop can see it.
2. On the desktop, select the phone in the sidebar. Its status is
   **Available to pair**.
3. On the **Overview** tab, click **Pair**.

Then, in both cases:

1. Look at both screens. The phone shows the code under **Pair with** or
   **wants to pair**. The desktop shows it on the phone's **Overview** tab,
   or in a dialog titled **Pair with … ?** when the phone started.

   ![The six-digit pairing code on the desktop](../images/desktop/pairing-code.png)

   ![The six-digit pairing code on the phone](../images/android/pairing-code.svg)

2. If the two codes are the same, tap **The codes match** on the phone and
   click **Codes match** on the desktop. You have 60 seconds; the phone shows
   the time that is left.

3. The phone shows **Paired with** and the desktop's name. Tap **Continue**
   and complete the companion device step.

> [!WARNING]
> If the codes differ, choose **Reject** on both devices. Different codes
> mean that another device on the network is answering in place of yours.
> Do not confirm. Try again with the QR code.

When the phone app is in the background, a pairing request from the desktop
arrives as a notification, **Pairing request from** and the desktop's name.
Tap it to open the code.

## Pair from the command line

`tether-cli` does everything the desktop app does.
[Command-line tools](../reference/cli.md) lists every option.

To pair by QR code, print the code in the terminal and scan it with the
phone:

```sh
tether-cli qr
```

On a terminal with a light background, add `--invert`.

To pair by six-digit code:

1. Open the Tether app on the phone and list the devices that the daemon
   sees:

   ```sh
   tether-cli devices
   ```

2. Request pairing. `<device-id>` is the phone's id from the list; a prefix
   that matches only one device is enough.

   ```sh
   tether-cli pair <device-id>
   ```

   The command prints the six-digit code and asks you to confirm.

3. Compare the code with the one on the phone. If they are the same, confirm
   in the terminal and tap **The codes match** on the phone.

When the phone started the pairing, show the code and confirm it with:

```sh
tether-cli confirm <device-id>
```

To refuse a pairing in progress:

```sh
tether-cli reject <device-id>
```

## Disconnect without unpairing

**Disconnect** closes the connection and keeps the pairing. Neither device
reconnects until you ask for it. Use it when you want the phone left alone
for a while.

1. On the desktop, open the phone's **Overview** tab and click
   **Disconnect**. On the phone, tap **Disconnect** on the PC's card.

   The desktop shows **Disconnected — press Connect to resume**.

2. To resume, click **Connect** on the desktop or tap **Connect** on the
   phone. Either device can resume, whichever one disconnected.

From the command line:

```sh
tether-cli disconnect <device-id>
tether-cli connect <device-id>
```

The hold is not stored. Restarting the daemon, the phone or the phone app's
background service ends it, and the devices connect again.

| | Disconnect | Unpair |
|---|---|---|
| Connection | Closed until you choose **Connect** | Closed |
| Trust between the devices | Kept | Removed on both |
| To use Tether again | **Connect** | Pair again |

## Unpair

Unpairing makes each device forget the other's key. You can start on either
device; it tells the other one.

- On the desktop: open the phone's **Overview** tab, click **Unpair** and
  confirm in the **Unpair … ?** dialog.
- On the phone: tap **Unpair** on the PC's card on the home screen and
  confirm.
- From the command line:

  ```sh
  tether-cli unpair <device-id>
  ```

If the other device was switched off or out of reach at that moment, it may
still list the pairing. Unpair there as well. A phone in this state shows
**The PC no longer trusts this phone – unpair and pair again** on the PC's
card.

## Pair again

Pair again after you have unpaired, reinstalled the phone app, or deleted the
desktop's data directory.

1. Make sure that neither device still lists the old pairing. Unpair on any
   device that does.
2. Pair by QR code or by six-digit code as described above.

A reinstalled phone app has a new identity, so the desktop treats it as a new
phone. Grants made over adb are lost with the old installation and must be
applied again.

## Pair more than one device

A phone can be paired with several desktops: tap **Add PC** on the phone for
each one. A desktop can be paired with several phones; each has its own entry
in the sidebar.
