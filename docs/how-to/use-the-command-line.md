# Script Tether from the command line

This guide shows how to drive Tether from scripts with `tether-cli`: how to
address a phone, how to follow events, and a set of recipes to adapt. It ends
with how to reach a debug daemon and how to call the daemon's D-Bus interface
without `tether-cli`.

`tether-cli` is installed with the desktop package. It talks to the daemon
(`tetherd`) over the session bus, so run it as your own user inside your
desktop session. [Command-line tools](../reference/cli.md) lists every command
and option; this page has recipes only.

## Find the device id

Every command that acts on a phone takes its device id.

1. List the devices:

   ```sh
   tether-cli devices
   ```

   ```text
   ID           NAME                     KIND     PAIRED  CONNECTED  BATTERY   STATE
   5b7a19c04e2d Example Phone            phone    yes     yes        82%+      paired
   ```

2. Use any prefix of the id that matches one device only. With one phone, a
   few characters are enough:

   ```sh
   tether-cli status 5b7a
   ```

If the prefix matches several devices, the command stops and lists them. In a
script, use the twelve characters that `devices` prints.

The examples below use `5b7a`. Replace it with a prefix of your phone's id.

## Check the result in a script

A command that fails prints the reason on standard error and exits with a
non-zero status. Commands that wait for the phone (`send`, `send-file`,
`dial`) report the phone's answer:

```sh
if tether-cli send 5b7a +15550100 "Backup finished"; then
    echo "sent"
else
    echo "not sent" >&2
fi
```

`send` and `send-file` take `--no-wait` to return as soon as the request is
queued.

`pair` and `confirm` ask a question on the terminal. Without a terminal they
refuse; pass `--yes` only in a script where you have checked the code another
way.

## Follow events with `watch`

`tether-cli watch` prints one line for each event from the daemon until you
press `Ctrl+C`:

```sh
tether-cli watch
```

```text
watching org.tether.Daemon (Ctrl-C to stop)
device 5b7a19c04e2d Example Phone paired=true connected=true
5b7a19c04e2d changed: BatteryLevel=81
5b7a19c04e2d notification: [0|com.example.chat|12|null|10123] Chat — Ada: See you at six
5b7a19c04e2d message 4211 [t17] inbox +15550100: Are you there?
5b7a19c04e2d FileReceived: /home/you/Downloads/Tether/report.pdf
5b7a19c04e2d INCOMING CALL [7] ringing incoming Ada <+15550100> route=phone (answer with `tether-cli answer 5b7a19c04e2d`)
5b7a19c04e2d calls: none
```

Each event line starts with the first twelve characters of the device id,
followed by the kind of event. Property changes read `changed:` and then
`Name=value` pairs; the names are the properties in the
[D-Bus API](../reference/dbus-api.md).

`watch` writes each line as it happens, so you can pipe it into a loop. See
[React to events](#react-to-events).

> [!WARNING]
> The output of `watch` contains message texts, notification texts and phone
> numbers. Do not write it to a file that others can read.

## Recipes

### Ring the phone from a keyboard shortcut

1. Open the desktop's keyboard settings and add a custom shortcut.
2. Set its command to:

   ```sh
   tether-cli ring 5b7a
   ```

The phone rings for at most 60 seconds. `tether-cli ring 5b7a stop` ends it
earlier.

### Send files from the file manager

In Files (Nautilus), add a script:

1. Create `~/.local/share/nautilus/scripts/Send to phone` with this content:

   ```sh
   #!/bin/sh
   # Sends the selected files to the phone with Tether.
   printf '%s\n' "$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS" |
   while IFS= read -r path; do
       [ -f "$path" ] && tether-cli send-file --no-wait 5b7a "$path"
   done
   ```

2. Make it executable:

   ```sh
   chmod +x ~/.local/share/nautilus/scripts/"Send to phone"
   ```

3. Right-click a file and choose **Scripts**, then **Send to phone**.

In Nemo (Cinnamon), add an action instead. Create
`~/.local/share/nemo/actions/send-to-phone.nemo_action`:

```ini
[Nemo Action]
Name=Send to phone
Comment=Send the selected files to the phone with Tether
Exec=tether-cli send-file --no-wait 5b7a %F
Icon-Name=document-send-symbolic
Selection=notnone
Extensions=nodirs;
```

The transfers appear on the **Files** tab of the Tether app, where you can
follow or cancel them.

### Send text or a command's output to the phone's clipboard

`clipboard send` reads standard input when you give it no text:

```sh
tether-cli clipboard 5b7a send "https://example.org/a-long-link"
hostname -I | tether-cli clipboard 5b7a send
```

Paste on the phone. To print the last text that the phone sent:

```sh
tether-cli clipboard 5b7a get
```

### Send a text message when a job ends

```sh
make backup && tether-cli send 5b7a +15550100 "Backup finished on $(hostname)"
```

The message goes out as an SMS from the phone's default SIM. Add `--sim` with
a subscription id from `tether-cli status 5b7a` to choose another.

### Silence the phone for a meeting

```sh
tether-cli dnd 5b7a priority
tether-cli volume 5b7a music 0
```

Switch Do Not Disturb off again with `tether-cli dnd 5b7a all`.

### Pause the phone's music

```sh
tether-cli media 5b7a pause
```

The phone is also an MPRIS player, so tools such as `playerctl` work as well.
See [Control media and the phone](control-media-and-phone.md).

### Save the newest screenshot from the phone

`photos` prints the newest items first, with the item id in the first column.
`fetch` downloads the original into the daemon's cache and prints its path on
the last line. The `grep` drops the notice that `photos` prints when it has to
ask the phone first:

```sh
id=$(tether-cli photos 5b7a screenshot --limit 1 | grep -v '^index' | awk 'NR==1 {print $1}')
cp "$(tether-cli fetch 5b7a "$id" | tail -n 1)" ~/Pictures/
```

Copy the file; do not move it. The cache belongs to the daemon.

### React to events

Read the output of `watch` line by line and match on the event:

```sh
#!/bin/sh
# Opens every PDF the phone sends, and logs incoming calls.
tether-cli watch | while read -r id event rest; do
    case "$event" in
        FileReceived:)
            case "$rest" in
                *.pdf) xdg-open "$rest" ;;
            esac
            ;;
        INCOMING)
            logger -t tether "phone $id: incoming call"
            ;;
    esac
done
```

`read -r id event rest` splits each line into the device id, the first word of
the event and the remainder. For `FileReceived:` the remainder is the path of
the file.

To act on a property, match the `changed:` lines. This prints a desktop
notification when the phone is fully charged:

```sh
tether-cli watch | while read -r id event rest; do
    case "$event $rest" in
        "changed: "*BatteryLevel=100*) notify-send "Phone charged" ;;
    esac
done
```

To keep a script like this running, start it with your desktop session, for
example from a systemd user unit.

## Talk to a debug daemon

A daemon built from the source tree can run next to the installed one under
another bus name. Set `TETHER_BUS_NAME` to that name and `tether-cli` talks to
it instead:

```sh
TETHER_BUS_NAME=org.tether.Debug tether-cli devices
TETHER_BUS_NAME=org.tether.Debug tether-cli watch
```

The debug daemon must have been started with the same `TETHER_BUS_NAME`.
[Debug Tether](../contributing/debugging.md) shows how to start one.

## Call D-Bus directly with `busctl`

Everything `tether-cli` does goes through the daemon's interface on the
session bus. `busctl` reaches the parts that have no command, and needs no
Tether tool at all. The bus name is `org.tether.Daemon`; the
[D-Bus API](../reference/dbus-api.md) is the full description.

1. List the device objects. The last part of each path is the full device id:

   ```sh
   busctl --user call org.tether.Daemon /org/tether/Daemon \
       org.tether.Daemon1 ListDevices
   ```

   ```text
   ao 1 "/org/tether/Devices/5b7a19c04e2d…"
   ```

   The real path has 64 hexadecimal characters after `Devices/`. D-Bus needs
   the full path; a prefix does not work here. Store it in a variable:

   ```sh
   dev=/org/tether/Devices/<full-id>
   ```

   Replace `<full-id>` with the id from the output.

2. See what an object offers:

   ```sh
   busctl --user introspect org.tether.Daemon "$dev" org.tether.Device1
   ```

3. Read a property:

   ```sh
   busctl --user get-property org.tether.Daemon "$dev" \
       org.tether.Device1 BatteryLevel
   ```

   ```text
   i 82
   ```

4. Call a method. After the method name come the signature of the arguments
   and the arguments. This rings the phone, then stops:

   ```sh
   busctl --user call org.tether.Daemon "$dev" org.tether.Device1 RingPhone b true
   busctl --user call org.tether.Daemon "$dev" org.tether.Device1 RingPhone b false
   ```

   This stops one phone app from sending notifications to the desktop, which
   has no `tether-cli` command:

   ```sh
   busctl --user call org.tether.Daemon "$dev" org.tether.Device1 \
       SetAppNotificationsEnabled sb com.example.spam false
   ```

5. Change a daemon setting:

   ```sh
   busctl --user set-property org.tether.Daemon /org/tether/Daemon \
       org.tether.Daemon1 ClipboardSync s to_phone
   ```

6. Watch the raw signals:

   ```sh
   busctl --user monitor org.tether.Daemon
   ```

For a debug daemon, use its bus name in place of `org.tether.Daemon`.

## Related pages

- [Command-line tools](../reference/cli.md): every command and option.
- [D-Bus API](../reference/dbus-api.md): every method, property and signal.
- [Report a bug](report-a-bug.md): which command output helps in a report.
