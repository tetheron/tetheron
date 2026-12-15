// SPDX-License-Identifier: GPL-3.0-or-later
//! Notifications grouped by app, as the notification list shows them.
//!
//! The list is one flat `GtkListBox`. An app with one notification is one
//! row. An app with several gets a header row (icon, name, count, "Dismiss
//! all") above its notifications; collapsed, only the newest of them is
//! shown. Groups are ordered by their newest notification, newest first, and
//! so are the notifications inside a group.
//!
//! This model keeps that layout and answers every change with the few
//! [`ListOp`]s that turn the list on screen into the new layout, so that one
//! notification coming or going touches one or two rows and never rebuilds
//! the list. It knows nothing about GTK.

use std::collections::HashSet;

use crate::i18n::ngettext_f;

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// Header of a group, by package.
    Header(String),
    /// A notification, by key.
    Row(String),
}

/// One change to the list on screen. Indices are positions in the list at
/// the moment the operation is applied, in the order given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListOp {
    Insert(usize, Item),
    Remove(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    key: String,
    when_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Group {
    package: String,
    /// Newest first.
    entries: Vec<Entry>,
}

impl Group {
    fn newest(&self) -> u64 {
        self.entries.first().map(|e| e.when_ms).unwrap_or(0)
    }

    fn visible(&self, expanded: bool) -> Vec<Item> {
        match self.entries.len() {
            0 => Vec::new(),
            1 => vec![Item::Row(self.entries[0].key.clone())],
            _ => {
                let shown = if expanded { self.entries.len() } else { 1 };
                let mut items = Vec::with_capacity(shown + 1);
                items.push(Item::Header(self.package.clone()));
                items.extend(
                    self.entries[..shown]
                        .iter()
                        .map(|e| Item::Row(e.key.clone())),
                );
                items
            }
        }
    }
}

/// What the header of a group shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    pub package: String,
    /// Number of notifications of this app.
    pub count: usize,
    pub expanded: bool,
    /// Key of the newest notification (its app name and icon label the group).
    pub newest_key: String,
}

/// The grouped layout of one device's notifications.
#[derive(Debug, Default)]
pub struct GroupedNotifications {
    /// Newest group first.
    groups: Vec<Group>,
    /// Packages whose group the user opened. Groups start collapsed, and an
    /// app keeps its state while its notifications come and go.
    expanded: HashSet<String>,
}

impl GroupedNotifications {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    /// Number of notifications.
    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.entries.len()).sum()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    fn is_expanded(&self, package: &str) -> bool {
        self.expanded.contains(package)
    }

    fn group_visible(&self, index: usize) -> Vec<Item> {
        let g = &self.groups[index];
        g.visible(self.is_expanded(&g.package))
    }

    /// Position in the list of the first row of group `index`.
    fn base(&self, index: usize) -> usize {
        self.groups[..index]
            .iter()
            .map(|g| match g.entries.len() {
                0 => 0,
                1 => 1,
                n if self.is_expanded(&g.package) => n + 1,
                _ => 2,
            })
            .sum()
    }

    fn group_index(&self, package: &str) -> Option<usize> {
        self.groups.iter().position(|g| g.package == package)
    }

    fn find(&self, key: &str) -> Option<(usize, usize)> {
        self.groups.iter().enumerate().find_map(|(gi, g)| {
            g.entries
                .iter()
                .position(|e| e.key == key)
                .map(|ei| (gi, ei))
        })
    }

    #[cfg(test)]
    /// The whole list, top to bottom.
    pub fn layout(&self) -> Vec<Item> {
        (0..self.groups.len())
            .flat_map(|i| self.group_visible(i))
            .collect()
    }

    /// The groups, top to bottom (apps with one notification included).
    pub fn groups(&self) -> Vec<GroupInfo> {
        self.groups
            .iter()
            .map(|g| GroupInfo {
                package: g.package.clone(),
                count: g.entries.len(),
                expanded: self.is_expanded(&g.package),
                newest_key: g.entries.first().map(|e| e.key.clone()).unwrap_or_default(),
            })
            .collect()
    }

    pub fn group(&self, package: &str) -> Option<GroupInfo> {
        self.groups().into_iter().find(|g| g.package == package)
    }

    /// Keys of one app's notifications, newest first ("Dismiss all").
    pub fn keys_of(&self, package: &str) -> Vec<String> {
        self.group_index(package)
            .map(|i| {
                self.groups[i]
                    .entries
                    .iter()
                    .map(|e| e.key.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The package a notification is grouped under.
    pub fn package_of(&self, key: &str) -> Option<&str> {
        self.find(key)
            .map(|(gi, _)| self.groups[gi].package.as_str())
    }

    /// True when the row of `key` is on screen (not folded away).
    pub fn is_shown(&self, key: &str) -> bool {
        match self.find(key) {
            Some((gi, ei)) => ei == 0 || self.is_expanded(&self.groups[gi].package),
            None => false,
        }
    }

    /// Where group `index` belongs: before the first group whose newest
    /// notification is older. A group that ties keeps its place.
    fn rank(&self, index: usize) -> usize {
        let newest = self.groups[index].newest();
        let mut pos = 0;
        for (i, g) in self.groups.iter().enumerate() {
            if i == index {
                continue;
            }
            let before = g.newest() > newest || (g.newest() == newest && i < index);
            if before {
                pos += 1;
            }
        }
        pos
    }

    /// Apply `change` to group `index` (which must exist afterwards unless it
    /// became empty) and return the operations for the list on screen.
    fn change_group(&mut self, index: usize, change: impl FnOnce(&mut Group)) -> Vec<ListOp> {
        let old_base = self.base(index);
        let old = self.group_visible(index);
        change(&mut self.groups[index]);

        if self.groups[index].entries.is_empty() {
            self.groups.remove(index);
            return (0..old.len()).map(|_| ListOp::Remove(old_base)).collect();
        }

        let target = self.rank(index);
        if target != index {
            let group = self.groups.remove(index);
            self.groups.insert(target, group);
            let mut ops: Vec<ListOp> = (0..old.len()).map(|_| ListOp::Remove(old_base)).collect();
            let new_base = self.base(target);
            ops.extend(
                self.group_visible(target)
                    .into_iter()
                    .enumerate()
                    .map(|(i, item)| ListOp::Insert(new_base + i, item)),
            );
            return ops;
        }
        diff(old_base, &old, &self.group_visible(index))
    }

    /// Add a notification, or move it after its time or app changed.
    /// Returns nothing when it is already in place.
    pub fn upsert(&mut self, package: &str, key: &str, when_ms: u64) -> Vec<ListOp> {
        let mut ops = Vec::new();
        if let Some((gi, ei)) = self.find(key) {
            let same_app = self.groups[gi].package == package;
            if same_app && self.groups[gi].entries[ei].when_ms == when_ms {
                return ops;
            }
            ops.extend(self.change_group(gi, |g| {
                g.entries.remove(ei);
            }));
        }
        let gi = match self.group_index(package) {
            Some(gi) => gi,
            None => {
                // An empty group shows nothing; `change_group` places it.
                self.groups.push(Group {
                    package: package.to_owned(),
                    entries: Vec::new(),
                });
                self.groups.len() - 1
            }
        };
        ops.extend(self.change_group(gi, |g| {
            // Newest first; among equals the later arrival comes first.
            let at = g
                .entries
                .iter()
                .position(|e| e.when_ms <= when_ms)
                .unwrap_or(g.entries.len());
            g.entries.insert(
                at,
                Entry {
                    key: key.to_owned(),
                    when_ms,
                },
            );
        }));
        ops
    }

    /// Remove a notification.
    pub fn remove(&mut self, key: &str) -> Vec<ListOp> {
        match self.find(key) {
            Some((gi, ei)) => self.change_group(gi, |g| {
                g.entries.remove(ei);
            }),
            None => Vec::new(),
        }
    }

    /// Open or fold one app's group.
    pub fn set_expanded(&mut self, package: &str, expanded: bool) -> Vec<ListOp> {
        if self.is_expanded(package) == expanded {
            return Vec::new();
        }
        let Some(gi) = self.group_index(package) else {
            if expanded {
                self.expanded.insert(package.to_owned());
            } else {
                self.expanded.remove(package);
            }
            return Vec::new();
        };
        let base = self.base(gi);
        let old = self.group_visible(gi);
        if expanded {
            self.expanded.insert(package.to_owned());
        } else {
            self.expanded.remove(package);
        }
        diff(base, &old, &self.group_visible(gi))
    }

    /// Forget everything (the list on screen is cleared by the caller).
    pub fn clear(&mut self) {
        self.groups.clear();
    }
}

/// Operations that turn `old` into `new`, both starting at list position
/// `base`: what they have in common at the start and at the end stays.
fn diff(base: usize, old: &[Item], new: &[Item]) -> Vec<ListOp> {
    let prefix = old
        .iter()
        .zip(new.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    let mut ops = Vec::new();
    for _ in prefix..old.len() - suffix {
        ops.push(ListOp::Remove(base + prefix));
    }
    for (i, item) in new[prefix..new.len() - suffix].iter().enumerate() {
        ops.push(ListOp::Insert(base + prefix + i, item.clone()));
    }
    ops
}

/// "3 notifications": the count in a group's header.
pub fn count_text(count: usize) -> String {
    // Translators: the number of notifications of one app, in the group's header.
    ngettext_f(
        "{n} notification",
        "{n} notifications",
        count as u64,
        &[("n", &count)],
    )
}

/// The toast after "Dismiss all" when the phone refused some.
pub fn dismiss_failed_text(failed: usize) -> String {
    ngettext_f(
        "{n} notification could not be dismissed.",
        "{n} notifications could not be dismissed.",
        failed as u64,
        &[("n", &failed)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list on screen: applies operations the way the widget does.
    #[derive(Default)]
    struct Screen(Vec<Item>);

    impl Screen {
        fn apply(&mut self, ops: Vec<ListOp>) -> usize {
            let n = ops.len();
            for op in ops {
                match op {
                    ListOp::Insert(i, item) => self.0.insert(i, item),
                    ListOp::Remove(i) => {
                        self.0.remove(i);
                    }
                }
            }
            n
        }
    }

    fn h(p: &str) -> Item {
        Item::Header(p.to_owned())
    }
    fn r(k: &str) -> Item {
        Item::Row(k.to_owned())
    }

    #[test]
    fn one_notification_of_an_app_has_no_header() {
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        s.apply(m.upsert("mail", "m1", 10));
        s.apply(m.upsert("chat", "c1", 20));
        assert_eq!(s.0, vec![r("c1"), r("m1")]);
        assert_eq!(m.layout(), s.0);
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn several_of_one_app_form_a_group_with_a_count() {
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        s.apply(m.upsert("chat", "c1", 10));
        s.apply(m.upsert("chat", "c2", 20));
        s.apply(m.upsert("chat", "c3", 30));
        // Collapsed: the header and the newest notification.
        assert_eq!(s.0, vec![h("chat"), r("c3")]);
        let g = m.group("chat").unwrap();
        assert_eq!(g.count, 3);
        assert!(!g.expanded);
        assert_eq!(g.newest_key, "c3");
        assert_eq!(count_text(g.count), "3 notifications");
        assert!(m.is_shown("c3"));
        assert!(!m.is_shown("c1"));

        s.apply(m.set_expanded("chat", true));
        assert_eq!(s.0, vec![h("chat"), r("c3"), r("c2"), r("c1")]);
        assert!(m.is_shown("c1"));
        s.apply(m.set_expanded("chat", false));
        assert_eq!(s.0, vec![h("chat"), r("c3")]);
    }

    #[test]
    fn newest_group_comes_first_and_moves_up_on_a_new_notification() {
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        s.apply(m.upsert("chat", "c1", 10));
        s.apply(m.upsert("chat", "c2", 20));
        s.apply(m.upsert("mail", "m1", 30));
        s.apply(m.upsert("shop", "s1", 5));
        assert_eq!(s.0, vec![r("m1"), h("chat"), r("c2"), r("s1")]);
        let order: Vec<String> = m.groups().into_iter().map(|g| g.package).collect();
        assert_eq!(order, ["mail", "chat", "shop"]);

        s.apply(m.upsert("shop", "s2", 40));
        assert_eq!(s.0, vec![h("shop"), r("s2"), r("m1"), h("chat"), r("c2")]);
        assert_eq!(m.layout(), s.0);
    }

    #[test]
    fn a_change_touches_few_rows() {
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        for i in 0..300u64 {
            let package = format!("app{}", i % 12);
            s.apply(m.upsert(&package, &format!("k{i}"), 1000 + i));
        }
        for p in 0..12 {
            s.apply(m.set_expanded(&format!("app{p}"), true));
        }
        assert_eq!(s.0.len(), 300 + 12);
        assert_eq!(m.layout(), s.0);

        // A new notification in the group that is already first: one row.
        let first = m.groups()[0].package.clone();
        assert_eq!(s.apply(m.upsert(&first, "new", 5000)), 1);
        // Removing one from the middle of a group: one row.
        assert_eq!(s.apply(m.remove("k150")), 1);
        // Folding a group removes its other rows and nothing else.
        let n = m.group(&first).unwrap().count;
        assert_eq!(s.apply(m.set_expanded(&first, false)), n - 1);
        // An update that changes neither time nor app: nothing.
        assert_eq!(s.apply(m.upsert(&first, "new", 5000)), 0);
        assert_eq!(m.layout(), s.0);
    }

    #[test]
    fn group_shrinks_to_a_plain_row_and_disappears() {
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        s.apply(m.upsert("chat", "c1", 10));
        s.apply(m.upsert("chat", "c2", 20));
        s.apply(m.upsert("mail", "m1", 15));
        assert_eq!(s.0, vec![h("chat"), r("c2"), r("m1")]);

        // The newest goes: the header goes too, and the group now ranks by
        // the one that is left.
        s.apply(m.remove("c2"));
        assert_eq!(s.0, vec![r("m1"), r("c1")]);
        s.apply(m.remove("c1"));
        assert_eq!(s.0, vec![r("m1")]);
        assert!(m.group("chat").is_none());
        s.apply(m.remove("m1"));
        assert!(s.0.is_empty());
        assert!(m.is_empty());
        assert!(m.remove("m1").is_empty());
    }

    #[test]
    fn dismiss_all_empties_exactly_one_group() {
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        for (p, k, w) in [
            ("chat", "c1", 10),
            ("mail", "m1", 20),
            ("chat", "c2", 30),
            ("chat", "c3", 40),
            ("mail", "m2", 50),
        ] {
            s.apply(m.upsert(p, k, w));
        }
        assert_eq!(m.keys_of("chat"), ["c3", "c2", "c1"]);
        assert_eq!(m.keys_of("nothing"), Vec::<String>::new());
        for key in m.keys_of("chat") {
            s.apply(m.remove(&key));
            assert_eq!(m.layout(), s.0);
        }
        assert_eq!(s.0, vec![h("mail"), r("m2")]);
        assert_eq!(m.group("mail").unwrap().count, 2);
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn expanded_state_survives_the_group_going_and_coming() {
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        s.apply(m.upsert("chat", "c1", 10));
        s.apply(m.upsert("chat", "c2", 20));
        s.apply(m.set_expanded("chat", true));
        s.apply(m.remove("c1"));
        s.apply(m.remove("c2"));
        s.apply(m.upsert("chat", "c3", 30));
        s.apply(m.upsert("chat", "c4", 40));
        assert_eq!(s.0, vec![h("chat"), r("c4"), r("c3")]);
    }

    #[test]
    fn a_newer_time_moves_a_notification_and_its_group() {
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        s.apply(m.upsert("chat", "c1", 10));
        s.apply(m.upsert("chat", "c2", 20));
        s.apply(m.upsert("mail", "m1", 30));
        s.apply(m.set_expanded("chat", true));
        assert_eq!(s.0, vec![r("m1"), h("chat"), r("c2"), r("c1")]);
        // The conversation c1 gets a new message.
        s.apply(m.upsert("chat", "c1", 40));
        assert_eq!(s.0, vec![h("chat"), r("c1"), r("c2"), r("m1")]);
        assert_eq!(m.layout(), s.0);
        assert_eq!(m.len(), 3);
    }

    #[test]
    fn random_changes_keep_screen_and_model_equal() {
        // A small deterministic generator; no dependency needed.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut m = GroupedNotifications::new();
        let mut s = Screen::default();
        for step in 0..4000u64 {
            let package = format!("app{}", next(7));
            let key = format!("k{}", next(60));
            match next(10) {
                0..=4 => {
                    // A key belongs to one app for its lifetime.
                    let package = m.package_of(&key).map(str::to_owned).unwrap_or(package);
                    s.apply(m.upsert(&package, &key, next(50) + step / 100));
                }
                5..=7 => {
                    s.apply(m.remove(&key));
                }
                8 => {
                    s.apply(m.set_expanded(&package, true));
                }
                _ => {
                    s.apply(m.set_expanded(&package, false));
                }
            }
            assert_eq!(m.layout(), s.0, "step {step}");
            // Groups are newest first.
            let groups = m.groups();
            assert_eq!(groups.iter().map(|g| g.count).sum::<usize>(), m.len());
        }
    }

    #[test]
    fn counts_are_worded_for_one_and_many() {
        assert_eq!(count_text(1), "1 notification");
        assert_eq!(count_text(2), "2 notifications");
        assert_eq!(
            dismiss_failed_text(1),
            "1 notification could not be dismissed."
        );
        assert_eq!(
            dismiss_failed_text(4),
            "4 notifications could not be dismissed."
        );
    }
}
