# SPDX-License-Identifier: GPL-3.0-or-later
"""Optional top-level send actions for Files (Nautilus 43 or later)."""

import logging
import re
from pathlib import Path

import gi

gi.require_version("Nautilus", "4.0")
from gi.repository import Gio, GLib, GObject, Nautilus


# tetherd's file_manager.rs already maintains localised, disambiguated labels
# and removes the scripts on unpair or opt-out. Read only the header. Never
# run a script or interpret the command it contains.
HEADER = re.compile(
    rb"#!/bin/sh\n# Written by Tetheron; changes are overwritten\n"
    rb"# tetheron-device: ([0-9a-f]{64})\n"
)


def device_id(script):
    try:
        if script.is_symlink() or not script.is_file():
            return None
        with script.open("rb", buffering=0) as stream:
            match = HEADER.match(stream.read(160))
        if match:
            return match[1].decode("ascii")
    except OSError:
        # A rename or an unpair can remove the entry while the menu opens.
        pass
    return None


def send(_item, script, device, argv):
    # A name can have been reused for a different phone since the menu opened.
    if device_id(script) != device:
        return
    try:
        Gio.Subprocess.new(argv, Gio.SubprocessFlags.NONE)
    except GLib.Error as error:
        logging.warning("Could not launch tether-cli: %s", error)


class TetheronMenu(GObject.GObject, Nautilus.MenuProvider):
    def get_file_items(self, files):
        if not files:
            return []
        paths = []
        for info in files:
            location = info.get_location()
            if not location.is_native() or info.get_file_type() != Gio.FileType.REGULAR:
                return []
            path = location.get_path()
            if not path:
                return []
            paths.append(path)

        cli = GLib.find_program_in_path("tether-cli")
        if not cli:
            return []
        directory = Path(GLib.get_user_data_dir()) / "nautilus" / "scripts"
        try:
            scripts = sorted(directory.iterdir())
        except OSError:
            return []

        items = []
        seen = set()
        for script in scripts:
            if script.name.startswith("."):
                continue
            device = device_id(script)
            if not device or device in seen:
                continue
            seen.add(device)
            item = Nautilus.MenuItem(
                name="Tetheron::send-" + device,
                # Files treats a single underscore as a mnemonic marker.
                label=script.name.replace("_", "__"),
                icon="org.tether.Tether",
            )
            argv = [cli, "send-file", "--notify", device, *paths]
            item.connect("activate", send, script, device, argv)
            items.append(item)
        return items
