# ADR-0022: Do-not-disturb sync is done by the daemon and copies changes only

- Status: accepted
- Date: 2027-01-02
- Deciders: maintainer, after issue 20 (request: "the last one that changed state should dictate for the other")
- Tags: `linux`, `daemon`

## Context

The desktop could already show and set the phone's Do Not Disturb
(`DndState`, `SetDnd`). Issue 20 asks for the two sides to follow each other.

The desktop side has no common interface. Each desktop keeps its switch in
its own place: GNOME and Cinnamon in GSettings, KDE Plasma behind
`org.freedesktop.Notifications` (`Inhibited`, `Inhibit`, `UnInhibit`), Xfce
in Xfconf. The desktop's switch is on or off; the phone has three kinds of
on.

Two things make a naive sync wrong. At connect the two sides may differ and
nothing says which one changed last. And every change we copy comes back as
a report from the other side, which must not be taken for a new change.

## Decision

The daemon does the sync, with the messages that exist. The phone app does
not change, so every released version of it works.

- Setting `dnd_sync` (D-Bus `DndSync`), off by default: it changes a setting
  of the desktop, which the user should choose.
- Only a change is copied, while the phone is connected. The first
  `DndState` of a connection and the first reading of the desktop are
  recorded, not copied.
- A phone's `DndState` is a change when its on/off value differs from the
  phone's last one and it is not the answer to our own `SetDnd` (same value,
  within 10 s). `PRIORITY`, `ALARMS` and `NONE` are on.
- The desktop turns a phone on as `PRIORITY` and off as `ALL`. A phone that
  is on its way to the wanted value (asked, not yet answered) is not asked
  again; one on its way to the other value is.
- When a phone sets the desktop, the other connected phones follow.
- The desktop is recognised by a bus name, not by `XDG_CURRENT_DESKTOP`: the
  daemon can start before the desktop and does not always inherit the
  variable. GSettings goes through the `gsettings` program, so the daemon
  needs no GLib.
- On Plasma the daemon holds an inhibition (`Inhibit`) while a phone keeps
  the desktop on.

Code: `desktop/crates/tetherd/src/desktop_dnd.rs` (the desktops) and
`features/dnd_sync.rs` (the rule, with unit tests).

## Consequences

### Positive

- No protocol change and no new Android permission.
- The rule is a small state machine that is tested without a desktop or a
  phone.
- A desktop we do not know leaves the setting without effect
  (`DndSyncDesktop` is empty) and nothing else changes.

### Negative / risks

- After a connect the two sides can differ until the user switches one.
- The phone's three modes become one; the desktop cannot ask for **Alarms
  only** or **Total silence** through the sync (the **Mode** row still can).
- Plasma: a Do Not Disturb the user started in Plasma cannot be ended by the
  daemon, so "off on the phone" leaves the desktop on in that case.
- Checked only on Cinnamon (X11) with the fake phone. GNOME uses the same
  code path with another key; Plasma and Xfce are written from their D-Bus
  interfaces and not run.
- A new desktop needs code. MATE, Budgie, COSMIC and others are not covered.

## Alternatives considered

- **Level sync at connect** (one side wins when they differ): there is no
  basis for choosing the side, and either choice surprises, for example a
  phone in bedtime mode silencing a desktop that just woke up, or the
  reverse.
- **A new protocol message with a timestamp of the last change**: would make
  "last change wins" exact across a disconnect, but needs both apps updated
  and clocks that agree. Can be added later if the gap at connect is felt.
- **Doing it in the GTK app**: the app does not always run; the daemon does.
- **GLib (`gio::Settings`) in the daemon**: a large dependency for two
  boolean keys.
- **`XDG_CURRENT_DESKTOP`**: not reliably in the environment of a systemd
  user service.
- **Writing Plasma's configuration (`plasmanotifyrc`)** to end a Do Not
  Disturb the user started: not an interface Plasma offers to other
  programs.

## Notes

The deferred "do-not-disturb aware delivery" (hold back mirrored
notifications while the phone is in Do Not Disturb) is a separate feature;
see `docs/reference/feature-parity.md`.
