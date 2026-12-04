# Make and receive calls

This guide shows how to answer and place phone calls from the desktop, how to
talk through the desktop's speakers and microphone, and how to move a call's
audio between the desktop and the phone.

Call control and call audio are separate. Answering, declining, dialling and
the call log work as soon as the phone is connected. Hearing the caller on the
desktop needs Bluetooth as well.
[About calls and call audio](../explanation/calls-and-audio.md) explains why.

Before you begin:

- The phone is [paired](pair-devices.md) and connected.
- In the Tether app on the phone, under **Settings**, the **Calls** and **Call
  history** features have their permissions. For call audio on the desktop,
  **Bluetooth for calls** needs its permission too. A row that says
  "Permission missing – tap to grant" still needs a tap.

The `tether-cli` examples use `5b7a` as the device id. Any unique prefix of the
id from `tether-cli devices` works.

## Answer, decline or silence an incoming call

When the phone rings, the desktop shows a call window with the caller's name,
and a desktop notification with **Answer** and **Decline**.

![The incoming-call window with the caller's name and the Decline and Answer buttons](../images/desktop/incoming-call.png)

In the call window:

- Click **Answer on PC** to answer and talk through the desktop. The button
  reads **Answer** when call audio on the desktop is not available; the audio
  then stays on the phone.
- Click **Answer on phone** to answer and keep the audio on the phone.
- Click **Decline** to reject the call.
- Click the muted-speaker button to silence the ringer on the phone and the
  desktop. The call keeps ringing silently.
- Click the close button or press `Esc` to hide the window. The phone keeps
  ringing.

The buttons react to the mouse only, so that typing in another window cannot
answer a call by accident.

```sh
tether-cli answer 5b7a
tether-cli decline 5b7a
tether-cli silence 5b7a
```

A call you did not answer leaves a "Missed call from" notification with
**Call back**.

## Mute or hang up during a call

A call that rang on the desktop or was dialled from it opens the in-call
window.

![The in-call window with the timer, the mute button, the audio buttons and the hang-up button](../images/desktop/in-call.png)

- Click **Mute** to mute the phone's microphone; click it again to unmute.
- Click the hang-up button (tooltip **Hang up**) to end the call.
- If a second call comes in, it appears in the same window with its own
  answer and decline buttons. Answering it puts the current call on hold.

If you close the window, the **Return to Call** button in the banner on the
phone's page and the **Return to call** entry in the tray menu reopen it.

```sh
tether-cli calls 5b7a
tether-cli mute 5b7a on
tether-cli mute 5b7a off
tether-cli hangup 5b7a
```

`calls` prints the current calls, where the audio is, and the Bluetooth state.

## Dial a number

1. Select the phone and open the **Calls** tab.
2. Type a name or a number into **Name or number**, or click the keypad. Hold
   `0` for `+`. Typing a name suggests matching contacts.
3. On a phone with two SIMs, choose the SIM (tooltip **SIM card to call
   from**).
4. Click the call button.

The phone places the call. The in-call window opens on the desktop.

![The Calls tab with the call-audio row, the recent calls and the dialler](../images/desktop/calls.png)

```sh
tether-cli dial 5b7a +15550100
tether-cli dial 5b7a +15550100 --sim 2
```

`--sim` takes the SIM's subscription id; `tether-cli status 5b7a` prints one
`sim <id>:` line per SIM.

## Use the call log

The **Calls** tab lists the phone's calls under **Recent calls**, newest first.
Scroll down to load older entries.

- Click the call button on a row to call that number.
- Click the message button (tooltip **Send a message**) to open a new message
  to that number.

Unseen missed calls are counted in a badge on the **Calls** tab and in a
**Missed calls** row on the **Overview** tab. Opening the **Calls** tab marks
them seen on the desktop. The phone's own call log does not change.

```sh
tether-cli calllog 5b7a
tether-cli calllog 5b7a --missed --limit 10
tether-cli calllog 5b7a --seen
```

`--seen` marks the missed calls seen after listing them.

## Set up call audio on the desktop

Call audio uses Bluetooth hands-free: the desktop acts as the phone's headset.
You pair the two over Bluetooth once.

You need a Bluetooth adapter in the desktop and Bluetooth switched on on both
devices. Keep the phone unlocked and nearby.

1. Open the **Calls** tab. The row under **Call audio** reads **Call audio
   not set up**.
2. Click **Set Up**, then **Start** in the **Set up call audio** dialog.
3. On the phone, tap Tether's "Pair with … over Bluetooth" notification if
   one appears, and accept Android's pairing request.
4. Compare the six-digit code in the dialog with the one on the phone. If
   they match, confirm on the phone.
5. Wait for **Call audio is set up** and click **Done**.

The row now reads **Call audio through this PC**. Calls you answer on the
desktop play through its default speakers and microphone.

If the row reads **Call audio disconnected** later, click **Connect**. To stop
using the desktop for calls without unpairing, click **Disconnect**.

If the row reads **Bluetooth is off**, switch Bluetooth on in the desktop's
settings first. If it reads **Bluetooth not available**, the desktop has no
usable adapter; call control still works and the audio stays on the phone.

```sh
tether-cli bt 5b7a status
tether-cli bt 5b7a pair
tether-cli bt 5b7a connect
tether-cli bt 5b7a disconnect
```

> [!NOTE]
> If earbuds or another headset are connected to the phone, Android may send
> the call there instead of to the desktop. Disconnect them for calls on the
> desktop.

## Move the audio between the desktop, the phone and the loudspeaker

During a call, the **Audio** buttons in the in-call window show where the
audio is and move it:

| Button | Audio plays on |
|---|---|
| **PC** | the desktop's speakers and microphone |
| **Phone** | the phone's earpiece |
| **Speaker** | the phone's loudspeaker |

The selection also follows a switch that you make on the phone.

```sh
tether-cli audio 5b7a pc
tether-cli audio 5b7a phone
tether-cli audio 5b7a speaker
```

Moving the audio from the desktop needs a one-time grant on the phone. Without
it, only **Phone** works from the desktop; to bring the audio to the desktop
you pick the desktop on the phone's own call screen, under Bluetooth.

To give the grant:

1. Connect the phone with adb. [Set up the enhanced tier](set-up-enhanced-tier.md)
   shows how.
2. Run on the desktop:

   ```sh
   adb shell appops set org.tether.android MANAGE_ONGOING_CALLS allow
   ```

The grant survives app updates but not an uninstall.
[Android permissions and grants](../reference/android-permissions.md) lists
every grant.

## Change the ringtone and media settings

1. Open the main menu and choose **Preferences** (`Ctrl+,`).
2. Under **Calls**, set:

   | Switch | Effect when on |
   |---|---|
   | **Answer calls on this PC** | a call you answer on the desktop moves its audio to the desktop |
   | **Ring on this PC** | the desktop plays a ringtone for incoming calls |
   | **Pause media during calls** | music and videos on the desktop pause while a call rings or is active, and resume afterwards |

```sh
tether-cli config call-audio-on-pc false
tether-cli config call-ringtone false
tether-cli config pause-media-on-call false
```

Without a value, each command prints the current setting.

Echo cancellation has no switch in the app. It is the `call_echo_cancel` key
in the daemon's configuration file; see
[Configuration and files](../reference/configuration.md).

## Known limits

- **No in-call keypad.** Android lets only the phone's own dialler send touch
  tones. For menus and PIN codes, use the keypad on the phone.
- No conference calls (merge or swap) and no video calls.
- The desktop cannot take the audio by itself. **PC** asks the phone to
  switch, which needs the grant above or a tap on the phone.
- Echo cancellation starts a few seconds into a call on the desktop.
- Occasional short static-like noises can occur during calls on the desktop.
- The phone's ringtone may play on the desktop next to the desktop's own.
- Call audio is verified on one set-up (PipeWire 1.0.5, WirePlumber 0.4.17,
  one Bluetooth adapter and one phone). A GNOME Wayland session is untested.

## Related pages

- [About calls and call audio](../explanation/calls-and-audio.md) gives the
  reasons behind these limits.
- [Troubleshoot](troubleshoot.md) covers calls without audio.
- [Command-line tools](../reference/cli.md) lists every option of the commands
  used here.
