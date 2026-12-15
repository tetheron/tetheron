// SPDX-License-Identifier: GPL-3.0-or-later
//! The notification list of the Overview tab, grouped by app.
//!
//! One flat boxed `GtkListBox`. An app with several notifications gets a
//! header row (app icon, name, count, "Dismiss All", fold arrow) above them;
//! folded, the newest one stays visible so that it can still be read and
//! answered. An app with one notification is a plain row.
//!
//! Why not `AdwExpanderRow`: it can only append rows, and the newest
//! notification belongs at the top; and a notification row would have to
//! change its parent whenever an app goes from one notification to two. With
//! header rows in a flat list every change is an insert or a remove of one or
//! two rows (`models::notification_groups` computes them), which stays quick
//! with a few hundred notifications.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::application::TetherApplication;
use crate::backend::Backend;
use crate::i18n::gettext;
use crate::models::notification_groups::{
    count_text, dismiss_failed_text, GroupedNotifications, Item, ListOp,
};
use crate::models::{DeviceObject, NotificationObject};
use crate::widgets::NotificationRow;

/// Header row of one app's group.
struct GroupHeader {
    row: adw::ActionRow,
    icon: gtk::Image,
    arrow: gtk::Image,
    dismiss: gtk::Button,
    /// Icon file currently shown, to avoid decoding it again.
    icon_path: RefCell<String>,
}

struct Inner {
    device_id: String,
    list: gtk::ListBox,
    model: RefCell<GroupedNotifications>,
    /// Every notification's row, on screen or folded away, by key.
    rows: RefCell<HashMap<String, NotificationRow>>,
    headers: RefCell<HashMap<String, Rc<GroupHeader>>>,
    /// The store's items in store order: `items-changed` tells positions,
    /// not which objects left.
    mirror: RefCell<Vec<NotificationObject>>,
}

/// Keeps a `GtkListBox` in step with a device's notification store.
#[derive(Clone)]
pub struct NotificationList {
    inner: Rc<Inner>,
}

impl NotificationList {
    /// Fill `list` from the device's notifications and follow their changes.
    pub fn new(device: &DeviceObject, list: &gtk::ListBox) -> Self {
        let this = Self {
            inner: Rc::new(Inner {
                device_id: device.id(),
                list: list.clone(),
                model: RefCell::new(GroupedNotifications::new()),
                rows: RefCell::new(HashMap::new()),
                headers: RefCell::new(HashMap::new()),
                mirror: RefCell::new(Vec::new()),
            }),
        };
        let store = device.notifications();
        let weak = Rc::downgrade(&this.inner);
        store.connect_items_changed(move |store, position, removed, added| {
            if let Some(inner) = weak.upgrade() {
                NotificationList { inner }.items_changed(store, position, removed, added);
            }
        });
        this.items_changed(store, 0, 0, store.n_items());
        this
    }

    fn items_changed(&self, store: &gio::ListStore, position: u32, removed: u32, added: u32) {
        let inner = &self.inner;
        let (position, removed) = (position as usize, removed as usize);
        let gone: Vec<NotificationObject> = {
            let mut mirror = inner.mirror.borrow_mut();
            let end = (position + removed).min(mirror.len());
            mirror.drain(position.min(end)..end).collect()
        };
        let new: Vec<NotificationObject> = (0..added)
            .filter_map(|i| store.item(position as u32 + i))
            .filter_map(|o| o.downcast::<NotificationObject>().ok())
            .collect();
        {
            let mut mirror = inner.mirror.borrow_mut();
            let at = position.min(mirror.len());
            mirror.splice(at..at, new.iter().cloned());
        }

        if !gone.is_empty() && inner.mirror.borrow().len() == new.len() {
            // The whole list was replaced (a fresh `GetNotifications`).
            inner.list.remove_all();
            inner.model.borrow_mut().clear();
            inner.rows.borrow_mut().clear();
            inner.headers.borrow_mut().clear();
        } else {
            for n in &gone {
                self.remove(&n.key());
            }
        }
        for n in &new {
            self.add(n);
        }
    }

    fn add(&self, n: &NotificationObject) {
        let inner = &self.inner;
        let key = n.key();
        let row = NotificationRow::new(&inner.device_id, n);
        inner.rows.borrow_mut().insert(key.clone(), row);

        // A new message in a conversation moves it (and its app) up; any
        // other update may change what the group's header shows.
        let weak = Rc::downgrade(inner);
        n.connect_revision_notify(move |n| {
            if let Some(inner) = weak.upgrade() {
                NotificationList { inner }.place(n);
            }
        });
        self.place(n);
    }

    /// Put a notification where its app and time say, and refresh the
    /// header of its group.
    fn place(&self, n: &NotificationObject) {
        let key = n.key();
        if !self.inner.rows.borrow().contains_key(&key) {
            return; // removed meanwhile
        }
        let package = n.package();
        let before = self
            .inner
            .model
            .borrow()
            .package_of(&key)
            .map(str::to_owned);
        let ops = self
            .inner
            .model
            .borrow_mut()
            .upsert(&package, &key, n.when_ms());
        self.apply(ops);
        if let Some(before) = before.filter(|b| *b != package) {
            self.refresh_header(&before);
        }
        self.refresh_header(&package);
    }

    fn remove(&self, key: &str) {
        let inner = &self.inner;
        let package = inner.model.borrow().package_of(key).map(str::to_owned);
        let ops = inner.model.borrow_mut().remove(key);
        self.apply(ops);
        inner.rows.borrow_mut().remove(key);
        if let Some(package) = package {
            self.refresh_header(&package);
        }
    }

    fn apply(&self, ops: Vec<ListOp>) {
        let inner = &self.inner;
        for op in ops {
            match op {
                ListOp::Remove(index) => {
                    if let Some(row) = inner.list.row_at_index(index as i32) {
                        inner.list.remove(&row);
                    }
                }
                ListOp::Insert(index, Item::Row(key)) => {
                    let row = inner.rows.borrow().get(&key).cloned();
                    if let Some(row) = row {
                        inner.list.insert(&row, index as i32);
                    }
                }
                ListOp::Insert(index, Item::Header(package)) => {
                    let header = self.header(&package);
                    inner.list.insert(&header.row, index as i32);
                }
            }
        }
    }

    fn header(&self, package: &str) -> Rc<GroupHeader> {
        if let Some(h) = self.inner.headers.borrow().get(package) {
            return h.clone();
        }
        let row = adw::ActionRow::builder()
            .activatable(true)
            .use_markup(false)
            .title_lines(1)
            .subtitle_lines(1)
            .build();
        row.add_css_class("notification-group-header");
        let icon = gtk::Image::new();
        icon.set_pixel_size(32);
        row.add_prefix(&icon);
        let dismiss = gtk::Button::builder()
            .label(gettext("Dismiss All"))
            .tooltip_text(gettext(
                "Dismiss every notification of this app on the phone",
            ))
            .valign(gtk::Align::Center)
            .build();
        dismiss.add_css_class("flat");
        row.add_suffix(&dismiss);
        let arrow = gtk::Image::from_icon_name("pan-end-symbolic");
        arrow.add_css_class("dim-label");
        row.add_suffix(&arrow);

        let weak = Rc::downgrade(&self.inner);
        let pkg = package.to_owned();
        row.connect_activated(move |_| {
            if let Some(inner) = weak.upgrade() {
                let list = NotificationList { inner };
                let expanded = list
                    .inner
                    .model
                    .borrow()
                    .group(&pkg)
                    .is_some_and(|g| g.expanded);
                list.set_expanded(&pkg, !expanded);
            }
        });
        let weak = Rc::downgrade(&self.inner);
        let pkg = package.to_owned();
        dismiss.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                NotificationList { inner }.dismiss_group(&pkg);
            }
        });

        let header = Rc::new(GroupHeader {
            row,
            icon,
            arrow,
            dismiss,
            icon_path: RefCell::new(String::new()),
        });
        self.inner
            .headers
            .borrow_mut()
            .insert(package.to_owned(), header.clone());
        header
    }

    /// Open or fold one app's group.
    pub fn set_expanded(&self, package: &str, expanded: bool) {
        let ops = self
            .inner
            .model
            .borrow_mut()
            .set_expanded(package, expanded);
        self.apply(ops);
        self.refresh_header(package);
    }

    /// Bring the header of `package` up to date, or drop it when the app has
    /// fewer than two notifications left.
    fn refresh_header(&self, package: &str) {
        let inner = &self.inner;
        let group = inner.model.borrow().group(package);
        let Some(group) = group.filter(|g| g.count > 1) else {
            inner.headers.borrow_mut().remove(package);
            return;
        };
        let Some(header) = inner.headers.borrow().get(package).cloned() else {
            return;
        };
        let rows = inner.rows.borrow();
        let newest = rows.get(&group.newest_key).map(|r| r.notification());
        let (name, icon_path) = match &newest {
            Some(n) if !n.app_name.is_empty() => (n.app_name.clone(), n.app_icon_path.clone()),
            Some(n) => (package.to_owned(), n.app_icon_path.clone()),
            None => (package.to_owned(), String::new()),
        };
        header.row.set_title(&name);
        header.row.set_subtitle(&count_text(group.count));
        header.arrow.set_icon_name(Some(if group.expanded {
            "pan-down-symbolic"
        } else {
            "pan-end-symbolic"
        }));
        header.row.set_tooltip_text(Some(&if group.expanded {
            gettext("Show only the newest notification of this app")
        } else {
            gettext("Show all notifications of this app")
        }));
        header
            .row
            .update_state(&[gtk::accessible::State::Expanded(Some(group.expanded))]);

        if *header.icon_path.borrow() != icon_path
            || header.icon.storage_type() == gtk::ImageType::Empty
        {
            let texture = (!icon_path.is_empty())
                .then(|| gdk::Texture::from_filename(&icon_path).ok())
                .flatten();
            match texture {
                Some(t) => header.icon.set_paintable(Some(&t)),
                None => header
                    .icon
                    .set_icon_name(Some("preferences-system-notifications-symbolic")),
            }
            *header.icon_path.borrow_mut() = icon_path;
        }

        let model = inner.model.borrow();
        let clearable = model
            .keys_of(package)
            .iter()
            .any(|k| rows.get(k).is_some_and(|r| r.notification().clearable));
        header.dismiss.set_sensitive(clearable);
    }

    /// "Dismiss All": every notification of the app that the phone lets the
    /// user dismiss, one after the other.
    fn dismiss_group(&self, package: &str) {
        let inner = &self.inner;
        let keys: Vec<String> = {
            let rows = inner.rows.borrow();
            inner
                .model
                .borrow()
                .keys_of(package)
                .into_iter()
                .filter(|k| rows.get(k).is_some_and(|r| r.notification().clearable))
                .collect()
        };
        if keys.is_empty() {
            return;
        }
        if let Some(header) = inner.headers.borrow().get(package) {
            header.dismiss.set_sensitive(false);
        }
        let backend = TetherApplication::default().backend();
        let this = self.clone();
        let package = package.to_owned();
        glib::spawn_future_local(async move {
            let failed = dismiss_all(backend.as_ref(), &this.inner.device_id, &keys).await;
            if failed > 0 {
                TetherApplication::default().toast(&dismiss_failed_text(failed));
            }
            // Whatever is left can be tried again.
            this.refresh_header(&package);
        });
    }

    /// Update the relative times of all rows (called periodically).
    pub fn refresh_times(&self) {
        for row in self.inner.rows.borrow().values() {
            row.refresh_time();
        }
    }

    /// Focus the reply entry of the notification `key`, opening its group
    /// when the row is folded away. Returns false if there is none.
    pub fn focus_reply(&self, key: &str) -> bool {
        let Some(row) = self.inner.rows.borrow().get(key).cloned() else {
            return false;
        };
        if !self.inner.model.borrow().is_shown(key) {
            let package = self.inner.model.borrow().package_of(key).map(str::to_owned);
            if let Some(package) = package {
                self.set_expanded(&package, true);
            }
        }
        row.grab_focus();
        row.focus_reply()
    }
}

/// Dismiss the notifications `keys` on the phone, one call each (the daemon
/// has no call for several). Returns how many the phone refused.
pub async fn dismiss_all(backend: &dyn Backend, device_id: &str, keys: &[String]) -> usize {
    let mut failed = 0;
    for key in keys {
        if let Err(e) = backend.dismiss_notification(device_id, key).await {
            tracing::warn!(key, "DismissNotification failed: {e}");
            failed += 1;
        }
    }
    failed
}

#[cfg(all(test, feature = "mock"))]
mod tests {
    use super::*;
    use crate::backend::mock::MockBackend;
    use crate::backend::BackendEvent;

    /// The mock phone's id (the first paired device).
    async fn phone(b: &MockBackend) -> String {
        b.list_devices()
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.paired && d.connected)
            .unwrap()
            .id
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mock_notifications_group_by_app_newest_first() {
        let (tx, _rx) = async_channel::unbounded();
        let b = MockBackend::new(tx);
        let id = phone(&b).await;
        let list = b.get_notifications(&id).await.unwrap();
        assert!(list.len() >= 4, "the mock has a handful of notifications");

        let mut model = GroupedNotifications::new();
        for n in &list {
            model.upsert(&n.package, &n.key, n.when_ms);
        }
        assert_eq!(model.len(), list.len());
        let groups = model.groups();
        // Every app once, counts add up, and the newest app is on top.
        let mut packages: Vec<&str> = groups.iter().map(|g| g.package.as_str()).collect();
        let n_groups = packages.len();
        packages.sort_unstable();
        packages.dedup();
        assert_eq!(packages.len(), n_groups);
        for g in &groups {
            let of_app = list.iter().filter(|n| n.package == g.package).count();
            assert_eq!(g.count, of_app, "{}", g.package);
        }
        let newest = list.iter().max_by_key(|n| n.when_ms).unwrap();
        assert_eq!(groups[0].package, newest.package);
        let newest_of: Vec<u64> = groups
            .iter()
            .map(|g| {
                list.iter()
                    .filter(|n| n.package == g.package)
                    .map(|n| n.when_ms)
                    .max()
                    .unwrap()
            })
            .collect();
        assert!(newest_of.windows(2).all(|w| w[0] >= w[1]), "{newest_of:?}");
        assert!(
            groups.iter().any(|g| g.count > 1),
            "the mock shows at least one app with several notifications"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dismiss_all_removes_one_app_and_leaves_the_rest() {
        let (tx, rx) = async_channel::unbounded();
        let b = MockBackend::new(tx);
        let id = phone(&b).await;
        let list = b.get_notifications(&id).await.unwrap();
        let mut model = GroupedNotifications::new();
        for n in &list {
            model.upsert(&n.package, &n.key, n.when_ms);
        }
        let group = model
            .groups()
            .into_iter()
            .find(|g| g.count > 1)
            .expect("an app with several notifications");
        let keys = model.keys_of(&group.package);
        assert_eq!(keys.len(), group.count);

        let failed = dismiss_all(b.as_ref(), &id, &keys).await;
        assert_eq!(failed, 0);

        // The phone confirms each one; the list follows those signals.
        let mut confirmed = 0;
        while confirmed < keys.len() {
            let ev = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .expect("NotificationRemoved in time")
                .unwrap();
            if let BackendEvent::NotificationRemoved { key, .. } = ev {
                assert!(keys.contains(&key));
                model.remove(&key);
                confirmed += 1;
            }
        }
        assert!(model.group(&group.package).is_none());
        assert_eq!(model.len(), list.len() - keys.len());
        let left = b.get_notifications(&id).await.unwrap();
        assert!(left.iter().all(|n| n.package != group.package));
        assert_eq!(left.len(), list.len() - keys.len());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dismiss_all_counts_what_the_phone_refuses() {
        let (tx, _rx) = async_channel::unbounded();
        let b = MockBackend::new(tx);
        let keys = vec!["a".to_owned(), "b".to_owned()];
        // A device the daemon does not know: every call fails.
        assert_eq!(dismiss_all(b.as_ref(), "no-such-device", &keys).await, 2);
    }
}
