# Milestone 3 verification checklist (calls)

Prerequisites: the M3 `.deb` installed (`sudo apt install ./desktop/target/debian/tether_*.deb && systemctl --user restart tetherd`), the M3 APK on the phone, call permissions granted:

```sh
for p in READ_PHONE_STATE ANSWER_PHONE_CALLS READ_CALL_LOG CALL_PHONE BLUETOOTH_CONNECT BLUETOOTH_ADVERTISE; do adb shell pm grant org.tether.android android.permission.$p; done
adb shell telecom add-or-remove-call-companion-app org.tether.android 1   # optional, per boot: per-call control and audio routing from the PC
```

Watch: `tether-cli watch`, `journalctl --user -fu tetherd`, `adb logcat -s Tether.Calls Tether.CallLog Tether.Bt`.

Verified 2026-11-11 with the release daemon: capabilities negotiated (`control: true dial: true`), call log synced with contact names, Bluetooth state reported (`unpaired`).

## Call control (no Bluetooth needed)

| # | Step | Expect |
|---|---|---|
| K1 | Call the phone from another phone | Banner + notification with Answer/Decline within ~1 s, ringtone on the PC, desktop media paused |
| K2 | Answer from the banner | Call active on the phone, in-call window with timer; audio on the phone |
| K3 | Mute / unmute, hang up from the PC | Phone mic mutes; call ends; log entry appears |
| K4 | Let a call ring out | "Missed call" notification with Call back; missed badge on the Calls tab |
| K5 | Decline from the notification | Caller hears rejection; not counted as missed |
| K6 | Dial from the Calls tab (a number you may call) | Phone places the call on the chosen SIM |
| K7 | Answer on the phone itself | Banner closes on the PC |

## Bluetooth and call audio on the PC

| # | Step | Expect |
|---|---|---|
| B1 | `rfkill list bluetooth` unblocked, `bluetoothctl show` Powered: yes | Preconditions |
| B2 | Calls tab → Set up call audio (or `tether-cli bt <id> pair`) | Stages discovering → confirm with a 6-digit code shown on both PC and phone → connecting → done; `tether-cli bt <id>` says `connected` |
| B3 | Incoming call → Answer on PC | `tether-cli calls <id>` shows `audio: pc`; two-way audio through PC speakers/mic; `pw-link -l \| grep bluez` shows the links |
| B4 | Switch audio PC → Phone → PC in the in-call window | Audio moves (with companion mode) or `route_unsupported` without it |
| B5 | After hang-up | Previous audio profile and default devices restored; earbuds still work |
| B6 | If audio stays on the phone | Note the phone card's profiles: `pw-dump \| jq '.[]\|select(.info.props."device.api"=="bluez5")\|.info.params.EnumProfile[].name'`; check `journalctl --user -u tetherd \| grep -E "HFP\|call audio"` |
