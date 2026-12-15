# Make and receive calls

This guide covers answering and placing phone calls from the desktop, and
talking through the desktop's speakers and microphone.

Answering, declining, dialling and the call log work as soon as the phone is
connected. Hearing the caller on the desktop needs Bluetooth as well, which
you [set up once](#set-up-call-audio-on-the-desktop).

Before you begin:

- The phone is [paired](pair-devices.md) and connected.
- In the Tetheron app on the phone, under **Settings**, the **Calls** and
  **Call history** features have their permissions. For call audio on the
  desktop, **Bluetooth for calls** needs its permission too. A row that says
  "Permission missing – tap to grant" still needs a tap.

## Answer, decline or silence an incoming call

When the phone rings, the desktop shows a call window with the caller's name,
and a desktop notification with **Answer** and **Decline**.

![The incoming-call window with the caller's name and the Decline and Answer buttons](../images/desktop/incoming-call.png)

In the call window:

- **Answer on PC** answers and puts the audio on the desktop. The button
  reads **Answer** when call audio on the desktop is not available, and the
  audio then stays on the phone.
- **Answer on phone** answers and keeps the audio on the phone.
- **Decline** rejects the call.
- The muted-speaker button silences the ringer on the phone and the desktop.
  The call keeps ringing silently.
- The close button or `Esc` hides the window. The phone keeps ringing.

The buttons react to the mouse only, so typing in another window cannot
answer a call by accident.

A call you did not answer leaves a "Missed call from" notification with
**Call back**.

## Mute or hang up during a call

A call that rang on the desktop or was dialled from it opens the in-call
window.

![The in-call window with the timer, the mute button, the audio buttons and the hang-up button](../images/desktop/in-call.png)

- **Mute** mutes the phone's microphone. Click it again to unmute.
- The hang-up button (tooltip **Hang up**) ends the call.
- A second incoming call appears in the same window with its own answer and
  decline buttons. Answering it puts the current call on hold.

If you close the window, the **Return to Call** button in the banner on the
phone's page and the **Return to call** entry in the tray menu reopen it.

## Dial a number

1. Select the phone and open the **Calls** tab.
2. Type a name or a number into **Name or number**, or click the keypad. Hold
   `0` for `+`. Typing a name suggests matching contacts.
3. On a phone with two SIMs, choose the SIM next to **Call with**.
4. Click the call button.

The phone places the call and the in-call window opens on the desktop.

**Call with** starts on the SIM you last used with that number, if the number
is in the loaded call log. Otherwise it starts on the SIM you last chose for
this phone. If you never chose one, it shows **Phone's default** and the phone
picks the SIM. If the phone has no default SIM for calls, or no longer has the
SIM you chose, the desktop shows **Choose a SIM for this call**.

![The Calls tab with the call-audio row, the recent calls and the dialler](../images/desktop/calls.png)

## Use the call log

The **Calls** tab lists the phone's calls under **Recent calls**, newest first.
Scroll down to load older entries. Each row has a call button, and a message
button (tooltip **Send a message**) that opens a new message to that number.
On a phone with two SIMs, each row names the SIM of the call, and the call
button calls back with that SIM.

Unseen missed calls are counted in a badge on the **Calls** tab and in a
**Missed calls** row on the **Overview** tab. Opening the **Calls** tab marks
them seen on the desktop. The phone's own call log does not change.

## Set up call audio on the desktop

For call audio the desktop connects to the phone as a Bluetooth hands-free
device, the way a headset does. You pair the two over Bluetooth once.

You need a Bluetooth adapter in the desktop and Bluetooth switched on on both
devices. Keep the phone unlocked and nearby.

1. Open the **Calls** tab. The row under **Call audio** reads **Call audio
   not set up**.
2. Click **Set Up**, then **Start** in the **Set up call audio** dialog.
3. On the phone, tap the "Pair with … over Bluetooth" notification if one
   appears, and accept Android's pairing request.
4. Compare the six-digit code in the dialog with the one on the phone. If
   they match, confirm on the phone.
5. Wait for **Call audio is set up** and click **Done**.

The row now reads **Call audio through this PC**. Calls you answer on the
desktop play through its default speakers and microphone.

What the row can read later:

| Row | What to do |
|---|---|
| **Call audio disconnected** | Click **Connect**. |
| **Bluetooth is off** | Switch Bluetooth on in the desktop's settings. |
| **Bluetooth not available** | The desktop has no usable adapter. Call control still works and the audio stays on the phone. |

To stop using the desktop for calls without unpairing, click **Disconnect**.

If earbuds or another headset are connected to the phone, Android may send
the call there. Disconnect them for calls on the desktop.

## Move the audio during a call

The **Audio** buttons in the in-call window show where the audio is and move
it:

| Button | Audio plays on |
|---|---|
| **PC** | the desktop's speakers and microphone |
| **Phone** | the phone's earpiece |
| **Speaker** | the phone's loudspeaker |

The selection also follows a switch that you make on the phone.

Moving the audio from the desktop needs a one-time grant on the phone. Without
it, only **Phone** works from the desktop. To bring the audio to the desktop
you then pick the desktop on the phone's own call screen, under Bluetooth.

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

## Change the call settings

1. Open the main menu and choose **Preferences** (`Ctrl+,`).
2. Under **Calls**, set:

   | Switch | Effect when on |
   |---|---|
   | **Answer calls on this PC** | a call you answer on the desktop moves its audio to the desktop |
   | **Ring on this PC** | the desktop plays a ringtone for incoming calls |
   | **Pause media during calls** | music and videos on the desktop pause while a call rings or is active, and resume afterwards |

Echo cancellation has no switch in the app. It is the `call_echo_cancel` key
in the daemon's configuration file. See
[Configuration and files](../reference/configuration.md).

## Do the same from the command line

`5b7a` stands for the device id. Any unique prefix of the id from
`tether-cli devices` works.

```sh
tether-cli answer 5b7a
tether-cli decline 5b7a
tether-cli silence 5b7a
tether-cli mute 5b7a on
tether-cli hangup 5b7a
tether-cli dial 5b7a +15550100 --sim 2
tether-cli calls 5b7a
tether-cli calllog 5b7a --missed --limit 10
tether-cli bt 5b7a pair
tether-cli audio 5b7a pc
tether-cli config call-ringtone false
```

`calls` prints the current calls, where the audio is, and the Bluetooth
state. `--sim` takes the SIM's subscription id, and `tether-cli status 5b7a`
prints one `sim <id>:` line per SIM. `calllog --seen` marks the missed calls
seen after listing them. `bt` also takes `status`, `connect` and
`disconnect`, and `audio` takes `pc`, `phone` or `speaker`. The settings are
`call-audio-on-pc`, `call-ringtone` and `pause-media-on-call`.
[Command-line tools](../reference/cli.md) has every option.

## Known limits

- There is no in-call keypad, because Android lets only the phone's own
  dialler send touch tones. For menus and PIN codes, use the keypad on the
  phone.
- No conference calls (merge or swap) and no video calls.
- Echo cancellation starts a few seconds into a call on the desktop.
- Occasional short static-like noises can occur during calls on the desktop.
- The phone's ringtone may play on the desktop next to the desktop's own.

## Related pages

- [About calls and call audio](../explanation/calls-and-audio.md) gives the
  reasons behind these limits.
- [Troubleshoot](troubleshoot.md) covers calls without audio.
