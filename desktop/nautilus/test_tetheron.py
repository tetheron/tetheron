# SPDX-License-Identifier: GPL-3.0-or-later
"""Run with python3 -m unittest discover -s desktop/nautilus."""

import os
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

# Exercise the provider without starting a desktop session or sending files.
gi = Mock()
gi.repository.GObject.GObject = type("GObject", (), {})
gi.repository.Nautilus.MenuProvider = type("MenuProvider", (), {})
with patch.dict(sys.modules, {"gi": gi, "gi.repository": gi.repository}):
    import tetheron


def selection(path, regular=True, native=True):
    info = Mock()
    info.get_location.return_value.is_native.return_value = native
    info.get_location.return_value.get_path.return_value = path
    info.get_file_type.return_value = tetheron.Gio.FileType.REGULAR if regular else None
    return info


def entry(script, device):
    script.write_bytes(
        b"#!/bin/sh\n# Written by Tetheron; changes are overwritten\n"
        b"# tetheron-device: " + device.encode() + b"\nexit 1\n"
    )


class MenuTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.scripts = Path(tmp.name) / "nautilus" / "scripts"
        self.scripts.mkdir(parents=True)
        self.first = self.scripts / "Send to Ada using Tetheron"
        entry(self.first, "a" * 64)
        tetheron.GLib.get_user_data_dir.return_value = tmp.name
        tetheron.GLib.find_program_in_path.return_value = "/opt/My App/tether-cli"
        tetheron.Nautilus.MenuItem.side_effect = self.menu_item
        self.launch = tetheron.Gio.Subprocess.new
        self.launch.reset_mock()
        self.menu = tetheron.TetheronMenu()

    @staticmethod
    def menu_item(**properties):
        item = SimpleNamespace(**properties)

        def connect(signal, callback, *args):
            assert signal == "activate"
            item.activate = lambda: callback(item, *args)

        item.connect = connect
        return item

    def test_separate_arguments_and_correct_phone(self):
        second = self.scripts / "发送到 Bob $(echo) — Tetheron"
        entry(second, "b" * 64)
        paths = ["/tmp/one ' file", "/tmp/two\n$(echo).txt"]
        items = self.menu.get_file_items([selection(path) for path in paths])
        self.assertEqual([item.label for item in items], [self.first.name, second.name])
        self.launch.assert_not_called()
        items[1].activate()
        self.launch.assert_called_once_with(
            ["/opt/My App/tether-cli", "send-file", "--notify", "b" * 64, *paths],
            tetheron.Gio.SubprocessFlags.NONE,
        )

    def test_underscores_are_literal_in_the_menu_only(self):
        self.first.rename(self.scripts / "Send to Ada_Phone__2 using Tetheron")
        (item,) = self.menu.get_file_items([selection("/tmp/my_file")])
        self.assertEqual(item.label, "Send to Ada__Phone____2 using Tetheron")
        item.activate()
        self.launch.assert_called_once_with(
            ["/opt/My App/tether-cli", "send-file", "--notify", "a" * 64, "/tmp/my_file"],
            tetheron.Gio.SubprocessFlags.NONE,
        )

    def test_only_local_regular_files(self):
        for invalid in (
            selection(None),
            selection("/folder", regular=False),
            selection("/remote", native=False),
        ):
            self.assertEqual(self.menu.get_file_items([selection("/file"), invalid]), [])
        self.assertEqual(self.menu.get_file_items([]), [])
        tetheron.GLib.find_program_in_path.return_value = None
        self.assertEqual(self.menu.get_file_items([selection("/file")]), [])

    def test_changed_or_removed_entry(self):
        files = [selection("/file")]
        (item,) = self.menu.get_file_items(files)
        entry(self.first, "c" * 64)
        item.activate()
        self.launch.assert_not_called()
        (replacement,) = self.menu.get_file_items(files)
        self.first.unlink()
        replacement.activate()
        self.launch.assert_not_called()
        self.assertEqual(self.menu.get_file_items(files), [])
        self.scripts.rmdir()
        self.assertEqual(self.menu.get_file_items(files), [])

    def test_rename_and_duplicate_device(self):
        renamed = self.scripts / "Send to Ada's phone using Tetheron"
        self.first.rename(renamed)
        entry(self.scripts / "Second label", "a" * 64)
        (item,) = self.menu.get_file_items([selection("/file")])
        self.assertEqual(item.name, "Tetheron::send-" + "a" * 64)
        self.assertIn(item.label, {renamed.name, "Second label"})

    def test_ignore_other_scripts_and_malformed_ids(self):
        self.first.write_bytes(b"#!/bin/sh\nexit 0\n")
        entry(self.scripts / "bad", "q" * 64)
        entry(self.scripts / "short", "a" * 63)
        entry(self.scripts / ".temporary", "b" * 64)
        if os.name == "posix":
            (self.scripts / "link").symlink_to(self.scripts / ".temporary")
        self.assertEqual(self.menu.get_file_items([selection("/file")]), [])
