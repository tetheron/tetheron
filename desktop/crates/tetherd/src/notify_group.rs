// SPDX-License-Identifier: GPL-3.0-or-later
//! The parts of the notification mirror that need no notification server:
//! what a mirrored phone notification looks like on the desktop, which ones
//! are shown as one group, and which ones must not alert (again).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use tether_core::Notification;
use tether_i18n::{gettext, ngettext_f};
use tether_proto::v1::NotificationPosted;

/// How long after a connect the phone's notifications count as its snapshot
/// of what is already there.
pub const SNAPSHOT_WINDOW_MS: u64 = 10_000;
/// After a reconnect, a snapshot notification not seen before alerts only
/// when it is at most this much older than the connect: it arrived while
/// the link was down. In the first session after the daemon started
/// nothing from before the connect alerts.
pub const SNAPSHOT_OLD_MS: u64 = 120_000;
/// Members a group keeps (the oldest are dropped from it beyond that).
pub const MAX_GROUP_MEMBERS: usize = 50;
/// Lines in the body of a group.
pub const GROUP_BODY_LINES: usize = 4;
/// Longest line in the body of a group, in characters.
const GROUP_LINE_CHARS: usize = 90;

// ----- text -------------------------------------------------------------------

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// One line: control characters and line breaks become spaces.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A readable label from an Android package name, for apps that sent no
/// name: `com.instagram.android` → `Instagram`.
pub fn package_label(package: &str) -> String {
    const SKIP: &[&str] = &[
        "com", "org", "net", "io", "de", "co", "uk", "app", "apps", "android", "mobile", "client",
        "lite", "main", "google", "www",
    ];
    let part = package
        .split('.')
        .rev()
        .find(|s| !s.is_empty() && !SKIP.contains(&s.to_ascii_lowercase().as_str()))
        .or_else(|| package.split('.').rev().find(|s| !s.is_empty()));
    let Some(part) = part else {
        // Translators: stands in for the name of an app on the phone that has no name.
        return gettext("Phone");
    };
    let part = part.replace('_', " ");
    let mut chars = part.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => gettext("Phone"),
    }
}

/// The app's name, or a label made from its package.
pub fn app_label(p: &NotificationPosted) -> String {
    let name = one_line(&p.app_name);
    if name.is_empty() {
        package_label(&p.package)
    } else {
        name
    }
}

/// Whether `title` already names the app (equals it or starts with it).
fn names_app(title: &str, app: &str) -> bool {
    let (t, a) = (title.to_lowercase(), app.to_lowercase());
    match t.strip_prefix(&a) {
        Some(rest) => rest.chars().next().is_none_or(|c| !c.is_alphanumeric()),
        None => false,
    }
}

/// Summary of one mirrored notification: `App · Title`, the app alone for
/// an empty title and the title alone when it names the app itself. A
/// conversation shows its own title (the group's name) there.
pub fn summary_for(p: &NotificationPosted) -> String {
    let app = app_label(p);
    let conversation = one_line(&p.conversation_title);
    let title = if p.conversation && !conversation.is_empty() {
        conversation
    } else {
        one_line(&p.title)
    };
    if title.is_empty() {
        app
    } else if names_app(&title, &app) {
        title
    } else {
        format!("{app} · {title}")
    }
}

/// Body of one mirrored notification (plain text). In a group conversation
/// the sender leads the text; `phone` is added as a last line when several
/// phones are paired.
pub fn body_for(p: &NotificationPosted, phone: Option<&str>) -> String {
    let mut body = if p.big_text.trim().is_empty() {
        p.text.clone()
    } else {
        p.big_text.clone()
    };
    let conversation = one_line(&p.conversation_title);
    if p.conversation && !conversation.is_empty() {
        let sender = p
            .messages
            .iter()
            .rev()
            .find(|m| !m.from_self)
            .map(|m| one_line(&m.sender))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                // Without messages the title is the sender when it is not the
                // conversation's own name.
                let t = one_line(&p.title);
                (!t.is_empty() && t != conversation).then_some(t)
            });
        if let Some(sender) = sender {
            if !body.starts_with(&format!("{sender}:")) {
                body = format!("{sender}: {body}");
            }
        }
    }
    if let Some(phone) = phone.map(str::trim).filter(|p| !p.is_empty()) {
        if body.trim().is_empty() {
            body = phone.to_string();
        } else {
            body = format!("{body}\n{phone}");
        }
    }
    body
}

/// Summary of a group: `App · 3 notifications`.
pub fn group_summary(newest: &NotificationPosted, count: usize) -> String {
    let app = app_label(newest);
    // Translators: title of several notifications of one app shown as one; {app} is the app's name.
    ngettext_f(
        "{app} · {n} notification",
        "{app} · {n} notifications",
        count as u64,
        &[("app", &app), ("n", &count)],
    )
}

/// Body of a group (plain text): the newest few as `Title: text`, newest
/// first, then how many more there are.
pub fn group_body(members: &[Notification], phone: Option<&str>) -> String {
    let mut lines: Vec<String> = members
        .iter()
        .rev()
        .take(GROUP_BODY_LINES)
        .map(|n| {
            let p = &n.posted;
            let title = one_line(&p.title);
            let text = one_line(if p.text.trim().is_empty() {
                &p.big_text
            } else {
                &p.text
            });
            let line = match (title.is_empty(), text.is_empty()) {
                (true, _) => text,
                (false, true) => title,
                (false, false) => format!("{title}: {text}"),
            };
            truncate_chars(&line, GROUP_LINE_CHARS)
        })
        .filter(|l| !l.is_empty())
        .collect();
    if members.len() > GROUP_BODY_LINES {
        let more = members.len() - GROUP_BODY_LINES;
        // Translators: last line of a group of notifications: {n} further ones are not listed.
        lines.push(ngettext_f(
            "+{n} more",
            "+{n} more",
            more as u64,
            &[("n", &more)],
        ));
    }
    if let Some(phone) = phone.map(str::trim).filter(|p| !p.is_empty()) {
        lines.push(phone.to_string());
    }
    lines.join("\n")
}

/// Escape text for a notification server that renders body markup.
pub fn escape_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// What the desktop notification of a slot shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    /// Notification summary.
    pub summary: String,
    /// Body as plain text.
    pub body: String,
    /// `key, label` pairs as the notification server takes them.
    pub actions: Vec<String>,
    /// Icon path, or empty.
    pub icon: String,
    /// A single conversation (stays until dismissed, `im.received`).
    pub conversation: bool,
    /// Placeholder of the inline reply field, when one is offered.
    pub reply_placeholder: Option<String>,
    /// The phone showed the newest one without sound.
    pub silent: bool,
}

/// Index of the remote-input action an inline reply of `p` goes to.
pub fn reply_index(p: &NotificationPosted) -> Option<i32> {
    p.actions
        .iter()
        .find(|a| a.remote_input)
        .and_then(|a| i32::try_from(a.index).ok())
}

/// Render the members of a slot (oldest first; never empty in practice).
/// Actions always belong to the newest member.
pub fn view(members: &[Notification], inline_reply: bool, phone: Option<&str>) -> View {
    let Some(newest) = members.last() else {
        return View {
            summary: String::new(),
            body: String::new(),
            actions: Vec::new(),
            icon: String::new(),
            conversation: false,
            reply_placeholder: None,
            silent: true,
        };
    };
    let p = &newest.posted;
    let single = members.len() == 1;
    let mut actions: Vec<String> = Vec::new();
    if p.has_content_intent {
        actions.push("default".into());
        actions.push(gettext("Open on phone"));
    }
    let mut reply_placeholder = None;
    for a in &p.actions {
        if a.remote_input {
            if single && inline_reply && reply_placeholder.is_none() {
                reply_placeholder = Some(if a.placeholder.is_empty() {
                    gettext("Reply")
                } else {
                    a.placeholder.clone()
                });
                actions.push("inline-reply".into());
            } else {
                actions.push(format!("reply-{}", a.index));
            }
        } else {
            actions.push(format!("action-{}", a.index));
        }
        actions.push(a.title.clone());
    }
    let path =
        |p: &Option<std::path::PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned());
    let icon = if single {
        path(&newest.icon_path).or_else(|| path(&newest.app_icon_path))
    } else {
        path(&newest.app_icon_path).or_else(|| path(&newest.icon_path))
    }
    .unwrap_or_default();
    if single {
        View {
            summary: summary_for(p),
            body: body_for(p, phone),
            actions,
            icon,
            conversation: p.conversation,
            reply_placeholder,
            silent: p.silent,
        }
    } else {
        View {
            summary: group_summary(p, members.len()),
            body: group_body(members, phone),
            actions,
            icon,
            conversation: false,
            reply_placeholder: None,
            silent: p.silent,
        }
    }
}

// ----- alerting ---------------------------------------------------------------

/// What the user would see of a notification; equal fingerprints mean
/// there is nothing new to show.
pub fn fingerprint(p: &NotificationPosted) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.package.hash(&mut h);
    p.title.hash(&mut h);
    p.text.hash(&mut h);
    p.big_text.hash(&mut h);
    p.sub_text.hash(&mut h);
    p.when_ms.hash(&mut h);
    p.conversation_title.hash(&mut h);
    p.messages.len().hash(&mut h);
    if let Some(m) = p.messages.last() {
        m.sender.hash(&mut h);
        m.text.hash(&mut h);
        m.ts_ms.hash(&mut h);
    }
    for a in &p.actions {
        a.title.hash(&mut h);
    }
    h.finish()
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    fingerprint: u64,
    session: u64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Session {
    number: u64,
    started_ms: u64,
}

/// Remembers what was shown per `(device, key)` so that the snapshot a
/// phone sends on every connect does not alert again.
#[derive(Default)]
pub struct Alerts {
    seen: HashMap<(String, String), Seen>,
    sessions: HashMap<String, Session>,
}

impl Alerts {
    /// The device connected at `now_ms`; its snapshot follows.
    pub fn session_started(&mut self, device: &str, now_ms: u64) {
        let s = self.sessions.entry(device.to_string()).or_default();
        s.number += 1;
        s.started_ms = now_ms;
    }

    /// Whether `p` should be shown on the desktop now. `on_screen` says
    /// that its desktop notification still exists.
    pub fn should_show(
        &mut self,
        device: &str,
        p: &NotificationPosted,
        on_screen: bool,
        now_ms: u64,
    ) -> bool {
        let session = self.sessions.get(device).copied().unwrap_or_default();
        let fp = fingerprint(p);
        let prev = self.seen.insert(
            (device.to_string(), p.key.clone()),
            Seen {
                fingerprint: fp,
                session: session.number,
            },
        );
        if prev.is_some_and(|s| s.fingerprint == fp) {
            return false;
        }
        let in_snapshot =
            session.number > 0 && now_ms < session.started_ms.saturating_add(SNAPSHOT_WINDOW_MS);
        // `when_ms` is the app's own and can be anything: a heuristic.
        let grace = if session.number <= 1 {
            0
        } else {
            SNAPSHOT_OLD_MS
        };
        let old = p.when_ms == 0 || p.when_ms.saturating_add(grace) < session.started_ms;
        // Quiet only for an old entry of the snapshot that is not on screen.
        !in_snapshot || p.update || on_screen || !old
    }

    /// The phone removed the notification.
    pub fn removed(&mut self, device: &str, key: &str) {
        self.seen.remove(&(device.to_string(), key.to_string()));
    }

    /// After the snapshot of the current session: forget what the phone no
    /// longer has. Returns those keys.
    pub fn prune(&mut self, device: &str) -> Vec<String> {
        let current = self.sessions.get(device).map(|s| s.number).unwrap_or(0);
        let gone: Vec<String> = self
            .seen
            .iter()
            .filter(|((d, _), s)| d == device && s.session < current)
            .map(|((_, k), _)| k.clone())
            .collect();
        for k in &gone {
            self.seen.remove(&(device.to_string(), k.clone()));
        }
        gone
    }

    /// The device was removed.
    pub fn forget_device(&mut self, device: &str) {
        self.seen.retain(|(d, _), _| d != device);
        self.sessions.remove(device);
    }
}

// ----- grouping ---------------------------------------------------------------

/// What shares one desktop notification.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Bucket {
    /// One notification on its own (its key).
    Single(String),
    /// The notifications of one app, split by Android group when the app
    /// uses groups.
    App {
        /// Android package.
        package: String,
        /// Android group name, or empty.
        group: String,
    },
}

/// One desktop notification of a device.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SlotKey {
    /// Device id.
    pub device: String,
    /// What it holds.
    pub bucket: Bucket,
}

/// The group an app assigned (`…|g:<name>` in Android's group key), or
/// empty for a notification without one.
fn android_group(group_key: &str) -> &str {
    group_key
        .split_once("|g:")
        .map(|(_, g)| g)
        .unwrap_or_default()
}

/// The bucket of a notification. Conversations are never merged: each has
/// its own inline reply.
pub fn bucket_for(p: &NotificationPosted, grouping: bool) -> Bucket {
    if !grouping || p.conversation || !p.messages.is_empty() || p.package.is_empty() {
        Bucket::Single(p.key.clone())
    } else {
        Bucket::App {
            package: p.package.clone(),
            group: android_group(&p.group_key).to_string(),
        }
    }
}

/// Show (or replace) the desktop notification of a slot.
#[derive(Clone, Debug, PartialEq)]
pub struct Render {
    /// The slot.
    pub slot: SlotKey,
    /// Desktop notification to replace, 0 for a new one.
    pub replaces: u32,
    /// Its members, oldest first.
    pub members: Vec<Notification>,
    /// Refresh without alerting (a member went away).
    pub quiet: bool,
}

/// What the caller has to do on the notification server.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Close a desktop notification.
    Close(u32),
    /// Show or replace one.
    Render(Render),
}

#[derive(Default)]
struct Slot {
    desktop_id: u32,
    members: Vec<Notification>,
}

/// Which phone notifications stand behind which desktop notification.
#[derive(Default)]
pub struct Grouper {
    slots: HashMap<SlotKey, Slot>,
    by_member: HashMap<(String, String), SlotKey>,
    by_desktop: HashMap<u32, SlotKey>,
}

impl Grouper {
    /// Whether the notification is part of a desktop notification that exists.
    pub fn on_screen(&self, device: &str, key: &str) -> bool {
        self.by_member
            .get(&(device.to_string(), key.to_string()))
            .and_then(|s| self.slots.get(s))
            .is_some_and(|s| s.desktop_id != 0)
    }

    fn render(&self, key: &SlotKey, quiet: bool) -> Option<Effect> {
        let slot = self.slots.get(key)?;
        Some(Effect::Render(Render {
            slot: key.clone(),
            replaces: slot.desktop_id,
            members: slot.members.clone(),
            quiet,
        }))
    }

    /// Take `key` out of its slot; the effect refreshes or closes what is left.
    fn detach(&mut self, device: &str, key: &str) -> Option<Effect> {
        let slot_key = self
            .by_member
            .remove(&(device.to_string(), key.to_string()))?;
        let slot = self.slots.get_mut(&slot_key)?;
        slot.members.retain(|m| m.posted.key != key);
        if slot.members.is_empty() {
            let id = slot.desktop_id;
            self.slots.remove(&slot_key);
            if id == 0 {
                return None;
            }
            self.by_desktop.remove(&id);
            return Some(Effect::Close(id));
        }
        self.render(&slot_key, true)
    }

    /// A notification was posted or updated.
    pub fn post(&mut self, device: &str, n: &Notification, grouping: bool) -> Vec<Effect> {
        let mut effects = Vec::new();
        let slot_key = SlotKey {
            device: device.to_string(),
            bucket: bucket_for(&n.posted, grouping),
        };
        let member = (device.to_string(), n.posted.key.clone());
        if self.by_member.get(&member).is_some_and(|k| *k != slot_key) {
            effects.extend(self.detach(device, &n.posted.key));
        }
        let slot = self.slots.entry(slot_key.clone()).or_default();
        // The newest is last: an update moves to the end.
        slot.members.retain(|m| m.posted.key != n.posted.key);
        slot.members.push(n.clone());
        let mut dropped = Vec::new();
        while slot.members.len() > MAX_GROUP_MEMBERS {
            dropped.push(slot.members.remove(0).posted.key);
        }
        for k in dropped {
            self.by_member.remove(&(device.to_string(), k));
        }
        self.by_member.insert(member, slot_key.clone());
        effects.extend(self.render(&slot_key, false));
        effects
    }

    /// The server answered a [`Render`] with `id`. `false` when the slot
    /// went away meanwhile: the caller closes `id`.
    pub fn posted(&mut self, slot_key: &SlotKey, id: u32) -> bool {
        let Some(slot) = self.slots.get_mut(slot_key) else {
            return false;
        };
        if slot.desktop_id != 0 && slot.desktop_id != id {
            self.by_desktop.remove(&slot.desktop_id);
        }
        slot.desktop_id = id;
        self.by_desktop.insert(id, slot_key.clone());
        true
    }

    /// The server refused a [`Render`] of a slot that was never shown.
    pub fn failed(&mut self, slot_key: &SlotKey) {
        if self.slots.get(slot_key).is_some_and(|s| s.desktop_id == 0) {
            self.drop_slot(slot_key);
        }
    }

    fn drop_slot(&mut self, slot_key: &SlotKey) -> Option<Slot> {
        let slot = self.slots.remove(slot_key)?;
        for m in &slot.members {
            self.by_member
                .remove(&(slot_key.device.clone(), m.posted.key.clone()));
        }
        if slot.desktop_id != 0 {
            self.by_desktop.remove(&slot.desktop_id);
        }
        Some(slot)
    }

    /// The phone removed a notification.
    pub fn removed(&mut self, device: &str, key: &str) -> Option<Effect> {
        self.detach(device, key)
    }

    /// Device and members (oldest first) behind a desktop notification.
    pub fn peek(&self, id: u32) -> Option<(String, Vec<Notification>)> {
        let key = self.by_desktop.get(&id)?;
        let slot = self.slots.get(key)?;
        Some((key.device.clone(), slot.members.clone()))
    }

    /// The desktop notification is gone (closed, or used by an action):
    /// forget its slot and return the device and the members it stood for.
    pub fn take(&mut self, id: u32) -> Option<(String, Vec<Notification>)> {
        let key = self.by_desktop.get(&id)?.clone();
        let slot = self.drop_slot(&key)?;
        Some((key.device, slot.members))
    }

    /// Forget a device without closing anything.
    pub fn forget_device(&mut self, device: &str) {
        self.slots.retain(|k, _| k.device != device);
        self.by_member.retain(|(d, _), _| d != device);
        self.by_desktop.retain(|_, k| k.device != device);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_proto::v1::{NotificationAction, NotificationMessage};

    fn posted(key: &str, package: &str, app: &str, title: &str, text: &str) -> NotificationPosted {
        NotificationPosted {
            key: key.into(),
            package: package.into(),
            app_name: app.into(),
            title: title.into(),
            text: text.into(),
            when_ms: 1_000_000,
            has_content_intent: true,
            ..Default::default()
        }
    }

    fn notif(key: &str, package: &str, app: &str, title: &str, text: &str) -> Notification {
        Notification {
            posted: posted(key, package, app, title, text),
            icon_path: None,
            app_icon_path: None,
        }
    }

    fn insta(key: &str, title: &str) -> Notification {
        notif(
            key,
            "com.instagram.android",
            "Instagram",
            title,
            "liked your photo",
        )
    }

    fn render(effects: &[Effect]) -> &Render {
        match effects.last() {
            Some(Effect::Render(r)) => r,
            other => panic!("expected a render, got {other:?}"),
        }
    }

    #[test]
    fn summary_names_the_app() {
        let p = posted("k", "com.whatsapp", "WhatsApp", "Alice", "hi");
        assert_eq!(summary_for(&p), "WhatsApp · Alice");
        assert_eq!(body_for(&p, None), "hi");
    }

    #[test]
    fn summary_of_an_empty_title_is_the_app() {
        let p = posted("k", "com.whatsapp", "WhatsApp", "  ", "hi");
        assert_eq!(summary_for(&p), "WhatsApp");
    }

    #[test]
    fn summary_does_not_repeat_the_app() {
        let same = posted("k", "com.whatsapp", "WhatsApp", "whatsapp", "x");
        assert_eq!(summary_for(&same), "whatsapp");
        let starts = posted(
            "k",
            "com.whatsapp",
            "WhatsApp",
            "WhatsApp Web is active",
            "x",
        );
        assert_eq!(summary_for(&starts), "WhatsApp Web is active");
        // A longer word that merely begins with the app's name is a title.
        let other = posted("k", "p", "Sign", "Signal lost", "x");
        assert_eq!(summary_for(&other), "Sign · Signal lost");
    }

    #[test]
    fn group_chat_shows_the_conversation_and_the_sender() {
        let mut p = posted("k", "com.whatsapp", "WhatsApp", "Family: Alice", "dinner?");
        p.conversation = true;
        p.conversation_title = "Family".into();
        p.messages = vec![
            NotificationMessage {
                sender: "Bob".into(),
                text: "hello".into(),
                ts_ms: 1,
                ..Default::default()
            },
            NotificationMessage {
                sender: "Alice".into(),
                text: "dinner?".into(),
                ts_ms: 2,
                ..Default::default()
            },
        ];
        assert_eq!(summary_for(&p), "WhatsApp · Family");
        assert_eq!(body_for(&p, None), "Alice: dinner?");
        // One-to-one chat: no conversation title, the sender is the title.
        let mut one = posted("k", "com.whatsapp", "WhatsApp", "Alice", "hi");
        one.conversation = true;
        assert_eq!(summary_for(&one), "WhatsApp · Alice");
        assert_eq!(body_for(&one, None), "hi");
    }

    #[test]
    fn empty_app_name_falls_back_to_a_package_label() {
        let p = posted("k", "com.instagram.android", "", "bob", "x");
        assert_eq!(summary_for(&p), "Instagram · bob");
        assert_eq!(package_label("org.telegram.messenger"), "Messenger");
        assert_eq!(package_label("com.android"), "Android");
        assert_eq!(package_label(""), "Phone");
        assert_eq!(package_label("de.my_bank.app"), "My bank");
    }

    #[test]
    fn phone_name_is_a_last_body_line() {
        let p = posted("k", "p", "App", "T", "text");
        assert_eq!(body_for(&p, Some("Pixel")), "text\nPixel");
        let empty = posted("k", "p", "App", "T", "");
        assert_eq!(body_for(&empty, Some("Pixel")), "Pixel");
    }

    #[test]
    fn markup_is_escaped() {
        assert_eq!(escape_markup("a <b> & c"), "a &lt;b&gt; &amp; c");
    }

    #[test]
    fn second_notification_of_an_app_forms_a_group() {
        let mut g = Grouper::default();
        let e = g.post("d", &insta("a", "alice"), true);
        let r = render(&e);
        assert_eq!((r.replaces, r.members.len(), r.quiet), (0, 1, false));
        assert!(g.posted(&r.slot.clone(), 7));
        assert!(g.on_screen("d", "a"));

        let e = g.post("d", &insta("b", "bob"), true);
        let r = render(&e);
        assert_eq!((r.replaces, r.members.len()), (7, 2));
        let v = view(&r.members, true, None);
        assert_eq!(v.summary, "Instagram · 2 notifications");
        assert_eq!(v.body, "bob: liked your photo\nalice: liked your photo");
        assert!(g.posted(&r.slot.clone(), 7));

        // Actions act on the newest member.
        let (device, members) = g.peek(7).unwrap();
        assert_eq!(device, "d");
        assert_eq!(members.last().unwrap().posted.key, "b");
    }

    #[test]
    fn group_body_lists_the_newest_few() {
        let members: Vec<Notification> = (0..6)
            .map(|i| insta(&format!("k{i}"), &format!("u{i}")))
            .collect();
        let body = group_body(&members, None);
        let lines: Vec<&str> = body.lines().collect();
        assert_eq!(lines.len(), GROUP_BODY_LINES + 1);
        assert!(lines[0].starts_with("u5:"));
        assert_eq!(lines[GROUP_BODY_LINES], "+2 more");
        assert_eq!(
            group_summary(&members[5].posted, 6),
            "Instagram · 6 notifications"
        );
    }

    #[test]
    fn different_apps_and_devices_never_merge() {
        let mut g = Grouper::default();
        let a = render(&g.post("d", &insta("a", "alice"), true))
            .slot
            .clone();
        let b = render(&g.post("d", &notif("b", "org.other", "Other", "t", "x"), true))
            .slot
            .clone();
        let c = render(&g.post("e", &insta("a", "alice"), true))
            .slot
            .clone();
        assert!(a != b && a != c && b != c);
    }

    #[test]
    fn android_groups_stay_apart_and_ungrouped_ones_merge() {
        let mut one = insta("a", "alice");
        one.posted.group_key = "0|com.instagram.android|g:direct".into();
        let mut two = insta("b", "bob");
        two.posted.group_key = "0|com.instagram.android|g:direct".into();
        let mut three = insta("c", "carol");
        three.posted.group_key = "0|com.instagram.android|g:likes".into();
        // No group of the app's own: Android's key is unique per notification.
        let mut four = insta("d", "dave");
        four.posted.group_key = "0|com.instagram.android|12|null|10234".into();
        let mut five = insta("e", "eve");
        five.posted.group_key = "0|com.instagram.android|13|null|10234".into();

        let mut g = Grouper::default();
        g.post("d", &one, true);
        assert_eq!(render(&g.post("d", &two, true)).members.len(), 2);
        assert_eq!(render(&g.post("d", &three, true)).members.len(), 1);
        g.post("d", &four, true);
        assert_eq!(render(&g.post("d", &five, true)).members.len(), 2);
    }

    #[test]
    fn conversations_are_never_merged() {
        let mut a = notif("a", "com.whatsapp", "WhatsApp", "Alice", "hi");
        a.posted.conversation = true;
        a.posted.actions = vec![NotificationAction {
            index: 1,
            title: "Reply".into(),
            remote_input: true,
            ..Default::default()
        }];
        let mut b = notif("b", "com.whatsapp", "WhatsApp", "Bob", "yo");
        b.posted.conversation = true;
        let mut g = Grouper::default();
        let ra = render(&g.post("d", &a, true)).clone();
        let rb = render(&g.post("d", &b, true)).clone();
        assert_ne!(ra.slot, rb.slot);
        assert_eq!((ra.members.len(), rb.members.len()), (1, 1));
        let v = view(&ra.members, true, None);
        assert!(v.conversation);
        assert_eq!(v.reply_placeholder.as_deref(), Some("Reply"));
        assert!(v.actions.contains(&"inline-reply".to_string()));
        assert_eq!(reply_index(&a.posted), Some(1));
    }

    #[test]
    fn grouping_off_keeps_every_notification_apart() {
        let mut g = Grouper::default();
        g.post("d", &insta("a", "alice"), false);
        let r = render(&g.post("d", &insta("b", "bob"), false)).clone();
        assert_eq!((r.replaces, r.members.len()), (0, 1));
    }

    #[test]
    fn group_offers_no_inline_reply() {
        let mut a = insta("a", "alice");
        a.posted.actions = vec![NotificationAction {
            index: 0,
            title: "Reply".into(),
            remote_input: true,
            ..Default::default()
        }];
        let v = view(&[insta("z", "zed"), a], true, None);
        assert_eq!(v.reply_placeholder, None);
        assert_eq!(
            v.actions,
            vec!["default", "Open on phone", "reply-0", "Reply"]
        );
    }

    #[test]
    fn update_replaces_the_member_and_moves_it_last() {
        let mut g = Grouper::default();
        let slot = render(&g.post("d", &insta("a", "alice"), true))
            .slot
            .clone();
        g.posted(&slot, 3);
        g.post("d", &insta("b", "bob"), true);
        let r = render(&g.post("d", &insta("a", "alice again"), true)).clone();
        assert_eq!(r.members.len(), 2);
        assert_eq!(r.members[1].posted.title, "alice again");
        assert_eq!(r.replaces, 3);
    }

    #[test]
    fn removal_refreshes_quietly_then_closes() {
        let mut g = Grouper::default();
        let slot = render(&g.post("d", &insta("a", "alice"), true))
            .slot
            .clone();
        g.posted(&slot, 5);
        g.post("d", &insta("b", "bob"), true);
        g.post("d", &insta("c", "carol"), true);

        match g.removed("d", "c") {
            Some(Effect::Render(r)) => {
                assert!(r.quiet);
                assert_eq!(r.replaces, 5);
                assert_eq!(r.members.len(), 2);
                assert_eq!(
                    view(&r.members, false, None).summary,
                    "Instagram · 2 notifications"
                );
            }
            other => panic!("{other:?}"),
        }
        match g.removed("d", "a") {
            Some(Effect::Render(r)) => {
                // One left: it is shown as itself again.
                assert_eq!(view(&r.members, false, None).summary, "Instagram · bob");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(g.removed("d", "b"), Some(Effect::Close(5)));
        assert_eq!(g.removed("d", "b"), None);
        assert!(g.peek(5).is_none());
    }

    #[test]
    fn closing_the_desktop_notification_returns_all_members() {
        let mut g = Grouper::default();
        let slot = render(&g.post("d", &insta("a", "alice"), true))
            .slot
            .clone();
        g.posted(&slot, 9);
        g.post("d", &insta("b", "bob"), true);
        let (device, members) = g.take(9).unwrap();
        assert_eq!(device, "d");
        let keys: Vec<&str> = members.iter().map(|m| m.posted.key.as_str()).collect();
        assert_eq!(keys, ["a", "b"]);
        assert!(g.take(9).is_none());
        assert!(!g.on_screen("d", "a"));
        // The next one of the app starts over.
        let r = render(&g.post("d", &insta("c", "carol"), true)).clone();
        assert_eq!((r.replaces, r.members.len()), (0, 1));
    }

    #[test]
    fn answer_for_a_vanished_slot_is_reported() {
        let mut g = Grouper::default();
        let slot = render(&g.post("d", &insta("a", "alice"), true))
            .slot
            .clone();
        assert_eq!(g.removed("d", "a"), None);
        assert!(!g.posted(&slot, 4));
    }

    #[test]
    fn failed_first_render_forgets_the_slot() {
        let mut g = Grouper::default();
        let slot = render(&g.post("d", &insta("a", "alice"), true))
            .slot
            .clone();
        g.failed(&slot);
        assert!(!g.on_screen("d", "a"));
        assert_eq!(g.removed("d", "a"), None);
    }

    #[test]
    fn group_is_capped() {
        let mut g = Grouper::default();
        for i in 0..(MAX_GROUP_MEMBERS + 5) {
            g.post("d", &insta(&format!("k{i}"), "x"), true);
        }
        let r = render(&g.post("d", &insta("last", "x"), true)).clone();
        assert_eq!(r.members.len(), MAX_GROUP_MEMBERS);
        assert_eq!(g.removed("d", "k0"), None);
    }

    #[test]
    fn forget_device_drops_everything_of_it() {
        let mut g = Grouper::default();
        let slot = render(&g.post("d", &insta("a", "alice"), true))
            .slot
            .clone();
        g.posted(&slot, 2);
        g.forget_device("d");
        assert!(g.peek(2).is_none());
        assert!(!g.on_screen("d", "a"));
    }

    // ----- alerting -------------------------------------------------------

    #[test]
    fn live_notification_alerts_once() {
        let mut a = Alerts::default();
        a.session_started("d", 1_000_000);
        let p = posted("k", "p", "App", "t", "x");
        let later = 1_000_000 + SNAPSHOT_WINDOW_MS + 1;
        assert!(a.should_show("d", &p, false, later));
        // Posted again unchanged: nothing new.
        assert!(!a.should_show("d", &p, true, later + 5));
        let mut changed = p.clone();
        changed.text = "y".into();
        assert!(a.should_show("d", &changed, true, later + 10));
    }

    #[test]
    fn snapshot_after_reconnect_does_not_alert_again() {
        let mut a = Alerts::default();
        a.session_started("d", 5_000_000);
        let mut p = posted("k", "p", "App", "t", "x");
        p.when_ms = 5_500_000;
        assert!(a.should_show("d", &p, false, 5_500_000));

        // Reconnect an hour later: the phone sends everything again.
        let again = 5_000_000 + 3_600_000;
        a.session_started("d", again);
        assert!(!a.should_show("d", &p, false, again + 500));
        assert!(!a.should_show("d", &p, true, again + 600));
        assert!(a.prune("d").is_empty());
    }

    #[test]
    fn old_snapshot_notification_never_seen_does_not_alert() {
        // Daemon start: nothing remembered, and nothing from before the
        // connect alerts.
        let mut first = Alerts::default();
        first.session_started("d", 10_000_000);
        let mut before = posted("before", "p", "App", "t", "x");
        before.when_ms = 10_000_000 - 1_000;
        assert!(!first.should_show("d", &before, false, 10_000_100));
        let mut after = posted("after", "p", "App", "t", "x");
        after.when_ms = 10_000_050;
        assert!(first.should_show("d", &after, false, 10_000_100));

        // A reconnect while the daemon ran.
        let mut a = Alerts::default();
        a.session_started("d", 1_000);
        let now = 10_000_000;
        a.session_started("d", now);
        let mut old = posted("old", "p", "App", "t", "x");
        old.when_ms = now - SNAPSHOT_OLD_MS - 1;
        assert!(!a.should_show("d", &old, false, now + 100));
        let mut no_time = posted("zero", "p", "App", "t", "x");
        no_time.when_ms = 0;
        assert!(!a.should_show("d", &no_time, false, now + 100));

        // One that arrived while the link was briefly down still alerts.
        let mut recent = posted("recent", "p", "App", "t", "x");
        recent.when_ms = now - 30_000;
        assert!(a.should_show("d", &recent, false, now + 100));

        // After the snapshot an old timestamp is no reason to stay quiet.
        let mut live = posted("live", "p", "App", "t", "x");
        live.when_ms = 1;
        assert!(a.should_show("d", &live, false, now + SNAPSHOT_WINDOW_MS));
        // An update during the snapshot is live as well.
        let mut upd = posted("upd", "p", "App", "t", "x");
        upd.when_ms = 1;
        upd.update = true;
        assert!(a.should_show("d", &upd, false, now + 100));
    }

    #[test]
    fn removed_notification_alerts_when_posted_anew() {
        let mut a = Alerts::default();
        let p = posted("k", "p", "App", "t", "x");
        assert!(a.should_show("d", &p, false, 50));
        a.removed("d", "k");
        assert!(a.should_show("d", &p, false, 60));
    }

    #[test]
    fn prune_returns_what_the_phone_no_longer_has() {
        let mut a = Alerts::default();
        a.session_started("d", 1_000_000);
        let keep = posted("keep", "p", "App", "t", "x");
        let gone = posted("gone", "p", "App", "t", "x");
        assert!(a.should_show("d", &keep, false, 1_000_100));
        assert!(a.should_show("d", &gone, false, 1_000_100));
        a.session_started("d", 2_000_000);
        assert!(!a.should_show("d", &keep, false, 2_000_100));
        assert_eq!(a.prune("d"), vec!["gone".to_string()]);
        // Dismissed on the phone while away: a later one alerts again.
        assert!(a.should_show("d", &gone, false, 2_100_000));
    }
}
