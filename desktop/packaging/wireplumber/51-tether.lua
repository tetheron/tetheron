-- SPDX-License-Identifier: GPL-3.0-or-later
-- Tether: Bluetooth hands-free (HFP HF) role for phone calls on the PC,
-- WirePlumber 0.4 (Ubuntu 24.04 / Linux Mint 22). See README.md next to this file.
--
-- Install only if your configuration overrides bluez5.roles without hfp_hf:
--   mkdir -p ~/.config/wireplumber/bluetooth.lua.d
--   cp 51-tether.lua ~/.config/wireplumber/bluetooth.lua.d/
--   systemctl --user restart wireplumber
--
-- This file runs after the stock 50-bluez-config.lua and only adjusts it.

-- Keep every default role and make sure the PC can act as a hands-free unit
-- (hfp_hf) for a phone, next to the audio-gateway roles headsets need.
bluez_monitor.properties["bluez5.roles"] =
  "[ a2dp_sink a2dp_source bap_sink bap_source hsp_hs hsp_ag hfp_hf hfp_ag ]"
-- PipeWire's own HFP implementation (not oFono / hsphfpd).
bluez_monitor.properties["bluez5.hfphsp-backend"] = "native"
-- Wideband speech (mSBC) when the adapter supports it.
bluez_monitor.properties["bluez5.enable-msbc"] = true

-- Optional: stop the phone from also using the PC as an A2DP speaker (media
-- would otherwise start playing on the PC). Replace the address with the one
-- `tether-cli bt <id> status` prints, then uncomment.
-- table.insert(bluez_monitor.rules, {
--   matches = { { { "device.name", "equals", "bluez_card.AA_BB_CC_DD_EE_FF" } } },
--   apply_properties = { ["bluez5.auto-connect"] = "[ hfp_ag hsp_ag ]" },
-- })
