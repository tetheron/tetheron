# Transfer files and photos

This guide covers sending files between the desktop and the phone, and
browsing the phone's photos and videos from the desktop.

Before you begin:

- The phone is [paired](pair-devices.md) and connected.
- For photos, the Tetheron app on the phone has the **Photos and videos**
  permission. See [Grant Android permissions](set-up-android-permissions.md).

The `tether-cli` examples use `5b7a` as the device id. Any unique prefix of
the id from `tether-cli devices` works.

## Send files from the desktop to the phone

Use any of these:

- Drag files from a file manager onto the phone's page in the Tetheron app.
  Any tab of the page accepts the drop.
- Open the **Files** tab and click **Send files…**.
- In the tray icon's menu, open the phone's entry and choose **Send files
  to** followed by the phone's name.

The transfer appears on the **Files** tab with its progress. To stop it, click
the cancel button on its row (tooltip **Cancel transfer**). The phone saves
the files to `Download/Tether`.

![The Files tab with a running and a finished transfer](../images/desktop/files.png)

If **Accept files automatically** is off in the phone app's **Settings**, the
phone first shows a notification with **Accept** and **Decline**. An offer
that is not answered within 60 seconds fails.

From the command line:

```sh
tether-cli send-file 5b7a ~/Documents/report.pdf ~/Pictures/photo.jpg
```

```text
offered as 3f9c2a
running 1048576/5242880 bytes
done 5242880/5242880 bytes
```

The command follows the transfer until it ends. Add `--no-wait` to return as
soon as the files are offered. To cancel a transfer, find its id and pass it
to `cancel-transfer`:

```sh
tether-cli transfers 5b7a
tether-cli cancel-transfer 5b7a <transfer-id>
```

### Send from the file manager

The daemon adds an entry for each paired phone to the right-click menu of
your file manager. It follows the phone: the entry is renamed with it and
goes when you unpair it.

1. Select one or more files in the file manager. Folders cannot be sent.
2. Right-click and choose **Send to** *phone's name* **using Tetheron**.

| File manager | Where the entry is |
|---|---|
| Nemo (Linux Mint, Cinnamon) | In the right-click menu |
| Dolphin (KDE Plasma) | In the right-click menu |
| Files (GNOME) | Under **Scripts** in the right-click menu |

A desktop notification tells you when the files have arrived, and when they
could not be sent, for example because the phone is not connected. The
transfer also appears on the **Files** tab.

An entry that is new can take a moment to show. Files (GNOME) shows
**Scripts** only after it was restarted: run `nautilus -q`, then open it
again.

To remove the entries, open **Preferences** and switch off **Send to phone
from the file manager** under **Files**, or run:

```sh
tether-cli config file-manager-entries false
```

Thunar (Xfce) keeps its actions in a file that Tetheron does not change. Add
the entry yourself: choose **Edit → Configure custom actions…**, add an
action with the command below, and tick **Other Files** and the other file
types on its **Appearance Conditions** tab.

```sh
tether-cli send-file --notify 5b7a %F
```

### Put the send actions directly in the Files menu

With GNOME Files 43 or newer, the optional nautilus-python extension adds
the same entries to the main right-click menu. The **Scripts** entries
still work without it.

1. Install the Python bindings for Files (`python3-nautilus` on Debian and
   Ubuntu). Check that `tether-cli` is on the desktop session's `PATH`.
2. From the root of the Tetheron source tree, run as your own user:

   ```sh
   extensions="${XDG_DATA_HOME:-$HOME/.local/share}/nautilus-python/extensions"
   install -Dm644 desktop/nautilus/tetheron.py "$extensions/tetheron.py"
   nautilus -q
   ```

3. Reopen Files, select one or more local files and right-click. Choose the
   entry for the phone you want. A selection that includes a folder or a
   remote file has no send actions.

The extension reads the labels and device IDs from Tetheron's entries in
**Scripts**. It starts `tether-cli send-file --notify` directly, without
running the scripts. The same preference controls both menus. To uninstall
only the extension, remove `tetheron.py` from the directory above and restart
Files with `nautilus -q`.

## Send files from the phone to the desktop

1. On the phone, select the files in any app and tap **Share**.
2. Choose **Send to PC** in the share sheet.
3. If more than one desktop is connected, pick the desktop.

The **Send files** button on the desktop's card in the Tetheron app on the
phone does the same.

The desktop saves the files to `~/Downloads/Tether`. A file whose name already
exists there is saved as `name (2).ext`. When a file has arrived, the Tetheron
app shows a message with an **Open folder** button, or a desktop notification
with **Open folder** and **Open** when its window is hidden.

Sharing text or a link to **Send to PC** does not create a file. The text
lands in the desktop clipboard. See [Sync the clipboard](sync-clipboard.md).

## Be asked before a file is accepted

By default the desktop accepts files from paired phones without asking.

1. Open the main menu and choose **Preferences** (`Ctrl+,`).
2. Under **Files**, switch off **Accept files from paired phones
   automatically**.

An incoming transfer then opens a dialog in the Tetheron app that lists the
files, with **Accept** and **Decline**.

From the command line, switch the setting off, watch for the offer and answer
it by its transfer id:

```sh
tether-cli config auto-accept-files false
tether-cli watch
```

```text
FileOffered from 5b7a19c04e2d: 3f9c2a report.pdf (5242880 bytes) (accept with `tether-cli accept-file 5b7a19c04e2d 3f9c2a`)
```

```sh
tether-cli accept-file 5b7a 3f9c2a
tether-cli accept-file 5b7a 3f9c2a --reject
```

## Change the download directory

1. Open **Preferences**.
2. Under **Files**, click the folder button on the **Download folder** row and
   choose a directory.

```sh
tether-cli config download-dir ~/Documents/FromPhone
tether-cli config download-dir
```

The second command prints the current value. The folder button at the top of
the **Files** tab opens the directory.

## Browse the phone's photos

1. Select the phone and open the **Photos** tab. Thumbnails load as you
   scroll.
2. Narrow the list with **All**, **Photos**, **Videos** or **Screenshots**, or
   with the album selector (**All albums**).
3. If something recent is missing, click the reload button (tooltip **Reload
   the photo index from the phone**).

![The Photos tab with the thumbnail grid and the filter buttons](../images/desktop/photos.png)

Then:

- Click a photo to download the original and open it with the default
  application.
- Right-click a photo and choose **Save as…** or **Copy**. **Copy** puts the
  image on the desktop clipboard.
- Drag a photo onto a file manager window or into an application that accepts
  files. The original is downloaded when you drop it.

### Download many photos

1. Select the photos. Any of these works:
   - Hold Ctrl and click photos one by one.
   - Click one photo with Ctrl held, then hold Shift and click another to
     select everything in between.
   - Move the pointer over a photo and click the round check mark in its
     corner.
   - Click the selection button (tooltip **Select photos**), then click the
     photos you want. On a touchscreen, press and hold a photo.
   - Press Ctrl+A to select all photos that are loaded. If the phone has
     more in this view, a bar offers **Select everything**, which loads the
     rest of the current filter and album and selects it.
2. Click **Download** in the bar at the bottom. The originals go to the
   folder for received files (see "Change the download directory"
   above). To use another folder, open the menu next to the button and
   choose **Download to…**.
3. A line above the bar shows the progress, for example "Downloading 12 of
   240". **Cancel** stops the download; files that are already downloaded
   stay.
4. When the download ends, the line says how many items were downloaded.
   **Show in folder** opens the folder. If some items failed, **Details**
   lists them, and **Try again** downloads only those.

A download never replaces a file. If the folder already has a file of the
same name, the new one is saved as `name (2).jpg`, then `name (3).jpg`.

Press Escape to clear the selection. To move several photos by hand, select
them and drag one of them onto a file manager window. For more than a few
dozen, **Download** is faster and shows progress.

From the command line:

```sh
tether-cli photos 5b7a screenshot --limit 20
tether-cli albums 5b7a
tether-cli photos 5b7a --album Camera
cp "$(tether-cli fetch 5b7a <media-id> | tail -n 1)" ~/Pictures/
```

The first column of `photos` is the item's id. `fetch` downloads the original
into the daemon's cache and prints the path of the file on its last line.
`tether-cli thumb 5b7a <media-id>` does the same for a thumbnail.

## Delete photos from the phone

> [!WARNING]
> Deleting removes the photo from the phone's storage. Tetheron has no trash
> to restore it from.

1. Right-click a photo and choose **Delete from phone**, or select several
   photos and click the delete button (tooltip **Delete from the phone**).
2. Confirm with **Delete**.
3. If the Tetheron window shows **Confirm the deletion on your phone to
   finish**, unlock the phone and confirm Android's prompt.

```sh
tether-cli delete-photo 5b7a <media-id> <media-id>
```

Android asks for the confirmation on the phone unless the Tetheron app has
all-files access. To give it, open the app on the phone, go to **Settings**
and tap **All files access** under **Special access**. With adb
[set up](set-up-enhanced-tier.md), you can run this on the desktop instead:

```sh
adb shell appops set org.tether.android MANAGE_EXTERNAL_STORAGE allow
```

The grant survives app updates but not an uninstall.

## Related pages

- [Command-line tools](../reference/cli.md) lists every option of the commands
  used here.
- [Configuration and files](../reference/configuration.md) describes
  `download_dir`, `auto_accept_files`, `file_manager_entries` and where the daemon caches photos.
- [Android permissions and grants](../reference/android-permissions.md) lists
  every grant.
