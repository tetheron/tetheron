# About discovery and connectivity

Before the phone and the desktop can talk, they have to find each other. After
that they have to stay connected for hours while the phone sleeps in a pocket,
and find each other again whenever an address changes. This page explains how
Tether does both, why it works on the local network first, and why the phone
app asks for the permissions and exemptions it asks for.

## Finding each other

No single discovery method works on every home or office network, so Tether
uses several at once and trusts none of them.

### mDNS

Both devices announce a service named `_tether._tcp` through mDNS, the
mechanism printers and media players use. It is the standard, routers mostly
let it through, and ordinary tools such as `avahi-browse` can see it, which
helps when diagnosing a problem.

On the desktop, Tether does not run its own mDNS responder. The Debian and
Ubuntu family already runs `avahi-daemon` on the mDNS port, and a second
responder would conflict with it, so the daemon publishes and browses through
Avahi. That makes `avahi-daemon` a required package. On the phone the app
uses Android's own service discovery.

mDNS fails more often than it should. Many access points drop or throttle
multicast traffic to save power, guest networks and "AP isolation" block it,
and Android's implementation is unreliable on some manufacturers' Wi-Fi
drivers.

### The UDP beacon

As a fallback, each device also sends a small broadcast packet every five
seconds. Broadcast gets through on some networks that mangle multicast. The
beacon uses port 7360, the same number as the TCP port, so the firewall needs
one entry for both.

The desktop sends beacons whenever the daemon runs. The phone sends them only
while the app is on screen, or for a minute after the screen turns on.
Android drops broadcast and multicast packets while the screen is off unless
an app holds a multicast lock, and holding that lock costs battery, so the
phone holds it only in those short windows. The result is deliberate: the
desktop advertises all the time, and the phone usually finds the desktop.

### Why both

mDNS alone fails on too many real networks. A beacon alone works on more
networks but is invisible to standard tools, and it is also blocked on the
phone when the screen is off. Together they cover nearly every network Tether
has been tried on. [ADR-0004](../adr/0004-discovery.md) lists the other
options that were considered, among them Bluetooth advertising and a
rendezvous server.

Neither mechanism is trusted. An announcement is a hint that says "try
dialling this address". Who is actually there is decided by the key in the
TLS handshake; see [About the security model](security-model.md).

Both mechanisms tell everyone on the local network a device's name and id.
You can switch discovery off on the desktop. Paired devices still reconnect
through the addresses they remember.

### Manual addresses and the QR code

Neither mechanism crosses from one subnet to another, and some networks block
both. For those cases you can enter the other device's address by hand. A
manual address is stored and dialled on every reconnect attempt, next to the
discovered ones.

The pairing QR code also carries the desktop's current addresses. A phone
that scans it can connect and pair even where discovery is blocked.

[Connect across networks](../how-to/connect-across-networks.md) shows how to
use a manual address.

## Staying connected

Both devices listen on TCP port 7360 and either may dial. This is on purpose.
The phone may be unreachable for incoming connections while it dozes, and the
desktop may be asleep when the phone comes home. Whichever device wakes up
first can restore the link. The alternative, in which only the desktop
listens and the phone always dials, was rejected for that reason.

Two devices that dial each other at the same moment end up with two
connections. Both sides apply the same fixed rule to pick the one to keep, so
no negotiation is needed.

Each side keeps a list of addresses for each paired device: discovered ones,
manual ones and the last one that worked. When the connection drops, it
dials them again, waiting one second at first and doubling up to a minute
between attempts.

Whether a connection is alive is decided by the connection itself, not by
discovery. An idle connection carries a ping every 15 seconds, and a side
that hears nothing for 45 seconds drops the connection and reconnects.

## Why the local network comes first

Phone Link works from anywhere because all its traffic goes through
Microsoft's cloud, with a Microsoft account on both ends. Tether has no
account and no cloud, so reaching the phone from another network needs
something else.

Two devices behind different routers cannot find each other without a
meeting point, and some pairs cannot connect directly at all and need a
relay. A meeting point or a relay is a server. Someone has to run it, keep it
up and deal with abuse, and a server that is on by default is a privacy
decision made for you. [ADR-0010](../adr/0010-reachability.md) therefore sets
this order:

1. **The local network first.** Every feature works with no hosted service.
   This is also where the features that need low latency (mirroring, calls,
   clipboard) are practical.
2. **A VPN or mesh network through a manual address.** If you already run
   Tailscale, ZeroTier or WireGuard, your devices share a virtual network.
   Enter the phone's or desktop's address on that network and Tether works
   across the internet today. This is a supported configuration. Requiring
   such a network was rejected; it stays an option.
3. **A relay, planned for Milestone 5.** The plan is a relay you can host
   yourself. Devices would prove their identity to it with their keys and
   meet by the id of their paired peer. The relay would pass the encrypted
   bytes along without being able to read them; it would see only which ids
   talk, when and how much. A hosted default may be offered, but it is never
   required and stays off until you opt in.

To keep the third step cheap, the code already treats a connection as an
opaque stream of bytes and does not assume the peer is on the local subnet.
The relay is meant to slot in without changing any feature or message.

One thing is ruled out for good: waking the phone through Google's push
service. It would require Google Play Services and a Google cloud project.

Until the relay exists, Tether does not match Phone Link's "works from
anywhere" unless you bring your own VPN.

## Disconnecting on purpose

Both apps have a **Disconnect** button. In the first release it closed the
connection, and the other side, seeing what looked like a network failure,
reconnected within a second.

Tether now sends a `Disconnect` message before closing. Both sides then hold:
they stop dialling each other until you press **Connect** on either device.
The pairing is untouched.

Three details follow from how the hold is built:

- The hold is kept in memory only. Restarting the daemon or the phone's
  service clears it.
- A hold stops outgoing dials, not incoming ones. If one side has forgotten
  the hold, because it restarted, its next dial is accepted and the hold
  ends on the other side too.
- When the daemon or the app shuts down it also says so, with the reason
  "shutdown". That is not a wish to stay apart, so the peer resumes as soon
  as discovery sees the device again.

Two other designs were considered. "Pause sync" would keep the connection
open and stop the features, but the phone would still show "connected" and
every feature would need a paused state. Treating a disconnect as a
temporary unpair would destroy the pairing for a passing wish.
[ADR-0012](../adr/0012-disconnect-hold.md) records the choice.

## How Android shapes the phone side

Android works hard to stop apps from running in the background, and a
connection that must deliver a notification within a second is exactly what
it tries to prevent. Most of what the phone app asks for during set-up exists
to keep that one connection alive. Tether uses the mechanisms Android
provides for this purpose and no tricks that an update is likely to break.

### The foreground service and its notification

The connection lives in a foreground service. Android requires such a service
to declare a type and to show a notification for as long as it runs. Tether
uses the type `connectedDevice`, which exists for apps that maintain a
connection to an external device. The general-purpose type for syncing data
is limited to six hours a day on Android 15, which rules it out.

That is why Tether shows a permanent notification. It is silent and has the
lowest importance. You can hide its channel in Android's settings; Android
then shows its own generic notice.

The service restarts after a reboot and after an app update, and it redials
when the network changes.

### Battery optimisation

When the phone is idle, Android's Doze mode suspends network access for most
apps, apart from occasional maintenance windows. An app that is exempt from
battery optimisation keeps its network access.

Tether asks for the exemption. Without it Tether still works, but with the
screen off a notification can take minutes to arrive, and the link is
restored when you turn the screen on. The app shows a warning while the
exemption is missing.

Tether does not hold the phone awake. It takes a wake lock only for the
duration of a file transfer. A permanent wake lock was rejected because of
the battery drain.

### Notification access and "restricted settings"

Reading notifications needs notification access, which you grant in
Android's settings. For an app that was not installed from an app store,
Android 13 and later disable that switch until you choose **Allow restricted
settings** in the app's info page. Tether is installed from a file, so every
user meets this once. The app detects the situation and shows the steps.

### The companion device registration

Android lets an app register another device as its companion. A registered
app is treated more gently in the background, and on Android 15 and later it
is allowed to see notifications that contain one-time codes, which Android
otherwise redacts for notification listeners it does not trust.

Tether was designed to use this, and the app offers it during set-up where
the phone allows it. On recent Android builds the permission for the kind of
registration that Tether needs is reserved for apps that the manufacturer
preinstalls. The first field test found this on a Samsung phone with
Android 16. There the step is skipped with an explanation, and Tether relies
on the foreground service and the battery exemption alone, which were
verified to survive forced Doze with notifications still delivered.

One consequence: on those builds, notifications with one-time codes reach
the desktop only after the "sensitive notifications" grant, which is part of
the [enhanced tier](privilege-tiers.md).

### Manufacturer app killers

Some manufacturers add their own limits on top of Android's. Samsung puts
apps to sleep after days without use unless they are listed under **Never
sleeping apps**. Xiaomi needs **Autostart** to be allowed. No programming
interface switches these, so the app can only guide you to the setting, and
it does so only on phones from those manufacturers.

### What was rejected

[ADR-0005](../adr/0005-android-background-model.md) lists the alternatives.
Scheduled background jobs run at most every 15 minutes and cannot hold a
connection. Google's push service contradicts the no-cloud rule. Using an
accessibility service to stay alive would be an abuse of an interface made
for assistive tools.

The price of doing it properly is a long set-up: a notification permission,
notification access with the restricted-settings detour, the battery
exemption and, on some phones, a manufacturer setting.
[Grant Android permissions](../how-to/set-up-android-permissions.md) walks
through them, and
[Android permissions and grants](../reference/android-permissions.md) lists
each one with what it is for.
