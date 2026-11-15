# WirePlumber drop-ins for Tether calls

Call audio on the PC uses PipeWire's native Bluetooth hands-free (HFP HF) role
([ADR-0015](../../../docs/adr/0015-calls-and-hfp-audio.md)). Stock WirePlumber
0.4.17 and 0.5 already enable `hfp_hf`, so **most systems need nothing**. These
files are shipped in `/usr/share/doc/tether/wireplumber/` and are never
installed automatically. Use one only when:

- `tether-cli bt <id> status` says `connected` but calls never move to the PC
  (`CallAudio` stays `phone` and `pw-dump | grep -c headset-audio-gateway`
  prints 0 during a call, even after choosing this PC on the phone's call
  screen), and
- your own WirePlumber configuration sets `bluez5.roles` without `hfp_hf`
  (`grep -r bluez5.roles ~/.config/wireplumber /etc/wireplumber`).

| File | WirePlumber | Copy to |
|---|---|---|
| `51-tether.lua` | 0.4 (`wireplumber --version`) | `~/.config/wireplumber/bluetooth.lua.d/` |
| `51-tether.conf` | 0.5 | `~/.config/wireplumber/wireplumber.conf.d/` |

Then `systemctl --user restart wireplumber` and reconnect the phone
(`tether-cli bt <id> disconnect && tether-cli bt <id> connect`).

Both files pin the default roles plus `hfp_hf`, select the native HFP backend
and enable mSBC wideband. Each has a commented rule that keeps the phone from
using the PC as an A2DP speaker. Echo cancellation needs no configuration:
`tetherd` runs PipeWire's echo canceller itself while a call uses the PC's own
speakers and microphone (`call_echo_cancel` in `config.toml`, default on).
