# Control media and the phone

This guide shows how to control what is playing on the phone, change its
volume, switch Do Not Disturb, ring the phone to find it, and read its battery,
SIM and Wi-Fi status from the desktop.

Before you begin: the phone is [paired](pair-devices.md) and connected. Media
controls need notification access on the phone; see
[Grant Android permissions](set-up-android-permissions.md).

The `tether-cli` examples use `5b7a` as the device id. Any unique prefix of the
id from `tether-cli devices` works.

![The Overview tab with the status header, connection buttons, the media card and the Calls and Phone screen groups](../images/desktop/overview.png)

## Control playback from the app

1. Start playback in any media app on the phone.
2. In the desktop app, select the phone. The **Overview** tab shows a card
   with the title, artist and album art.
3. Use the **Previous**, **Play / pause** and **Next** buttons, drag the
   position slider to seek, and drag the volume slider (tooltip **Phone media
   volume**) to change the phone's media volume.

The card follows the phone's active media session and disappears when nothing
is playing.

From the command line:

```sh
tether-cli media 5b7a
tether-cli media 5b7a toggle
tether-cli media 5b7a next
tether-cli media 5b7a seek 90000
```

Without an action, `media` lists the phone's media sessions; the active one is
marked with `*`. The actions are `play`, `pause`, `toggle`, `next`, `prev`,
`stop` and `seek` with a position in milliseconds.

## Use the keyboard media keys

The daemon presents the phone as a media player to the desktop (an MPRIS
player), so nothing needs to be configured:

1. Start playback on the phone.
2. Press the keyboard's play/pause, next or previous key, or use the desktop's
   media applet. The phone appears there under its own name.

The Tether app does not need to be open. If a media player on the desktop is
also running, the desktop decides which player the keys control.

## Control playback with `playerctl`

The player's name is `tether_` followed by the first eight characters of the
device id.

1. Find the name:

   ```sh
   playerctl --list-all
   ```

   ```text
   tether_5b7a19c0
   ```

2. Address the player by that name:

   ```sh
   playerctl --player=tether_5b7a19c0 play-pause
   playerctl --player=tether_5b7a19c0 next
   playerctl --player=tether_5b7a19c0 metadata
   ```

The player exists only while the phone is connected and has a media session.

## Change the phone's volume

The slider on the media card sets the media volume. The other streams are
available from the command line:

```sh
tether-cli volume 5b7a
```

```text
music         7/15
ring          5/15
call          3/5
notification  5/15
alarm         9/15
```

Set a stream with its name and a level between 0 and the maximum shown:

```sh
tether-cli volume 5b7a ring 0
tether-cli volume 5b7a music 10
```

The streams are `music`, `ring`, `call`, `notification` and `alarm`.

## Switch Do Not Disturb

The phone must allow Tether to change the setting. Once, on the phone: open
the Tether app, go to **Settings** and tap **Do Not Disturb access** under
**Special access**. Until then the switch on the desktop is greyed out.

1. On the **Overview** tab, under **Phone**, switch **Do not disturb** on.
2. Optional: choose the **Mode**: **Priority only**, **Alarms only** or
   **Total silence**.

A change made on the phone shows on the desktop too.

```sh
tether-cli dnd 5b7a
tether-cli dnd 5b7a priority
tether-cli dnd 5b7a all
```

The values are `all` (Do Not Disturb off), `priority`, `alarms` and `none`
(total silence). Without a value, the command prints the current state.

## Find the phone

1. On the **Overview** tab, under **Phone**, click **Ring phone** on the
   **Find my phone** row. The phone plays an alarm at full volume, also in
   silent mode.
2. To stop it, tap **Stop** on the phone or click **Stop ringing** on the
   desktop. The alarm stops by itself after 60 seconds.

```sh
tether-cli ring 5b7a
tether-cli ring 5b7a stop
```

To let the phone show the alert over the lock screen, tap **Full-screen
alerts** under **Special access** in the phone app's **Settings** once.

## Check battery, SIM and Wi-Fi

In the app, the top of the **Overview** tab shows:

- the battery level, and **Charging** while the phone charges;
- one entry per SIM with the carrier and the network type; hover for the
  signal strength;
- the Wi-Fi network name;
- **Airplane mode** while it is on.

The tray icon's tooltip shows the connected phone and its battery level. The
daemon posts a desktop notification once per discharge when the phone drops to
15 % or below while it is not charging.

If the SIM entries are missing, grant **Signal and SIM status** in the phone
app's **Settings**.

From the command line, `devices` has the battery level (a `+` marks charging)
and `status` has the rest:

```sh
tether-cli devices
```

```text
ID           NAME                     KIND     PAIRED  CONNECTED  BATTERY   STATE
5b7a19c04e2d Example Phone            phone    yes     yes        82%+      paired
```

```sh
tether-cli status 5b7a
```

```text
name:          Example Phone
connected:     true (held: false)
capabilities:  notifications messages media volume dnd ring connectivity clipboard
wifi:          "HomeNetwork" level 3
airplane mode: false
sim 1:         ExampleTel LTE 3/4 (data)
dnd:           all (can change: true)
ringing:       false
```

## Related pages

- [Command-line tools](../reference/cli.md) lists every option of the commands
  used here.
- [D-Bus API](../reference/dbus-api.md) describes the MPRIS player and the
  status properties.
- [Make and receive calls](make-calls.md) covers pausing desktop media during
  calls.
