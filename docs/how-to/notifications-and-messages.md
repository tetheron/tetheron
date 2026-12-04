# Handle notifications and messages

This guide shows how to see and answer phone notifications on the desktop, and
how to read, search and send SMS and MMS messages.

Before you begin:

- The phone is [paired](pair-devices.md) and connected.
- For notifications, Tether on the phone has notification access. For
  messages, it has the SMS, Phone and Contacts permissions. See
  [Grant Android permissions](set-up-android-permissions.md).

The `tether-cli` commands take a device id. Any unique prefix of the id works;
`tether-cli devices` lists the ids. The examples use `5b7a`.

## See the phone's notifications

1. Open the Tether app on the desktop and select the phone in the sidebar.
2. On the **Overview** tab, scroll to **Notifications**. The list is live:
   a notification that appears or disappears on the phone does the same here.

![The Overview tab with the status header, connection buttons, the media card and the Calls and Phone screen groups](../images/desktop/overview.png)

Each phone notification also appears as a regular desktop notification, unless
you [switch that off](#change-what-the-desktop-shows).

From the command line:

```sh
tether-cli notifications 5b7a
```

```text
[0|com.example.chat|12|null|10123] Chat — Ada (conversation)
    See you at six
    action 0: Reply [reply]
    action 1: Mark as read
    action -1: open on phone
```

The text in square brackets is the notification key. The other notification
commands need it.

## Act on a notification

In the app, each notification row has:

- one button for every action the phone app offers (for example
  "Mark as read");
- **Open on phone**, which opens the notification on the phone;
- a reply box, when the phone app accepts a typed reply.

From a desktop notification: click the notification to open it on the phone,
or click one of its action buttons.

From the command line, pass the key and the action index. Index `-1` opens the
notification on the phone:

```sh
tether-cli notify-act 5b7a '<key>' 1
tether-cli notify-act 5b7a '<key>' -1
```

Replace `<key>` with the key from `tether-cli notifications`. Quote it: keys
contain `|`.

If an action does nothing, the notification is probably gone from the phone,
or the phone app marked it as not actionable.

## Reply to a notification

1. In the notification row, type into the reply box.
2. Press `Enter` or click the send button. The app shows **Reply sent**.

From a desktop notification, click **Reply**. The Tether window opens with the
reply box of that notification focused. On desktops whose notification service
supports inline replies (KDE Plasma), you type the reply into the notification
itself.

From the command line, give the reply text after the index of the action
marked `[reply]`:

```sh
tether-cli notify-act 5b7a '<key>' 0 "On my way"
```

## Dismiss a notification

- In the app: click the × button on the row (tooltip **Dismiss on phone**).
- On the desktop: dismiss the desktop notification.
- From the command line:

  ```sh
  tether-cli dismiss 5b7a '<key>'
  ```

All three remove the notification on the phone too. A notification that you
dismiss on the phone disappears from the desktop.

## Change what the desktop shows

To stop one phone app from sending notifications to this desktop:

1. On the phone's **Overview** tab, click **Notification settings…**.
2. In the **Notifications from** dialog, switch the app off under **Apps**.
   An app appears in the list once the phone has sent a notification from it.

Apps that are switched off are filtered on the phone and never reach the
desktop.

To keep notifications in the Tether window only, without desktop
notifications:

1. Open the main menu and choose **Preferences** (`Ctrl+,`).
2. Under **Notifications**, switch off **Show phone notifications on this
   desktop**.

```sh
tether-cli config desktop-notifications false
```

On the phone, the Tether app's main screen has the same controls from the other
side: **Sync notifications** switches mirroring off for every paired desktop,
and the **Apps** list below it excludes single apps. **Include ongoing
notifications** in the phone app's **Settings** also mirrors persistent
notifications such as downloads and navigation.

## Read messages

1. Select the phone and open the **Messages** tab. The conversations are on
   the left, newest first.
2. Click a conversation. Scroll up to load older messages.
3. Click an image to open it. Click another kind of attachment to open it with
   the default application.

![The Messages tab with a conversation open](../images/desktop/messages.png)

The first sync after pairing copies the whole SMS and MMS history to the
desktop and can take a minute. After that, the messages are readable while the
phone is away.

> [!NOTE]
> Tether is not the phone's default SMS app. Opening a conversation marks it
> read on the desktop only, and the desktop cannot delete messages.
> [ADR-0011](../adr/0011-sms-non-default-app.md) explains why.

From the command line:

```sh
tether-cli conversations 5b7a
tether-cli messages 5b7a <thread>
```

Replace `<thread>` with the thread id in the first column of `conversations`.
`messages` lists attachments with a `part_id`; download one into the daemon's
cache and print its path with:

```sh
tether-cli attachment 5b7a <part-id>
```

## Search messages

1. On the **Messages** tab, type into **Search conversations and messages**.
2. Matching conversations and, under **Messages**, matching message texts
   appear. Click a result to open it.

```sh
tether-cli search 5b7a "boarding pass"
```

## Send a message

To answer in an existing conversation:

1. Open the conversation.
2. Type into the box at the bottom and press `Enter`. `Shift+Enter` starts a
   new line.

To start a new conversation:

1. Click the **New message** button above the conversation list.
2. In the **To:** field, type a name or a number. Pick the contact from the
   suggestions, or pick the row marked **Send to this number**.
3. Write the message and press `Enter`.

A message that fails shows **Not sent** and a **Retry** button.

```sh
tether-cli send 5b7a +15550100 "Running ten minutes late"
```

The command waits for the phone's result. Add `--no-wait` to return as soon as
the message is queued.

### Attach files

1. Click the paper-clip button (tooltip **Attach files (sent as MMS)**) and
   choose the files, or drop files onto the message box.
2. Send the message. It goes out as an MMS.

```sh
tether-cli send 5b7a +15550100 "The photo" --attach ~/Pictures/photo.jpg
```

Repeat `--attach` for several files.

> [!NOTE]
> Receiving MMS and downloading attachments are verified. Sending MMS is not
> yet verified on a carrier network. If an MMS fails, send it from the phone.

### Send to a group

In the **To:** field of a new message, add several recipients. The message is
sent as a group MMS.

```sh
tether-cli send 5b7a +15550100 --to +15550101 --to +15550102 "Dinner at eight?"
```

### Choose the SIM

On a phone with two SIMs, a SIM selector (tooltip **SIM used for sending**)
appears next to the send button. Choose the SIM before you send.

From the command line, pass the SIM's subscription id. `tether-cli status`
prints one `sim <id>:` line per SIM:

```sh
tether-cli status 5b7a
tether-cli send 5b7a +15550100 --sim 2 "Sent from the second SIM"
```

## Reply from a desktop notification

A new incoming message raises a desktop notification with the sender and the
start of the text, unless that conversation is open in the app.

1. Click **Reply** on the notification. The Tether window opens on that
   conversation with the message box focused.
2. Type the reply and press `Enter`.

To switch these notifications off, open **Preferences** and switch off
**Notify about new messages** under **Notifications**, or run:

```sh
tether-cli config message-notifications false
```

While message sync is active, the daemon hides the notification that the
phone's own SMS app posts, so that you do not see each message twice.

## What RCS means here

RCS chats ("chat features" in Google Messages and Samsung Messages) are not in
the SMS and MMS stores that Tether reads, and Android has no public RCS
interface for other apps. The result:

- RCS conversations do not appear on the **Messages** tab.
- An incoming RCS message still arrives as a notification from the phone's
  messaging app. [Reply to it](#reply-to-a-notification) like any other
  notification.
- You cannot start an RCS chat from the desktop. A message sent from the
  **Messages** tab is always an SMS or an MMS.

## Related pages

- [Command-line tools](../reference/cli.md) lists every option of the commands
  used here.
- [Troubleshoot](troubleshoot.md) covers notifications that stop arriving.
