// SPDX-License-Identifier: GPL-3.0-or-later
//! `CallLogObject`: one call-log entry in a `gio::ListStore`, plus the
//! reconcile step that applies a merged call log to a store with the fewest
//! insert/replace/remove operations (so the list keeps its scroll position
//! while older pages stream in).

use std::cell::RefCell;

use gtk::gio;
use gtk::glib;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;

use crate::backend::CallLogEntry;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CallLogObject {
        pub entry: RefCell<CallLogEntry>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CallLogObject {
        const NAME: &'static str = "TetherCallLogObject";
        type Type = super::CallLogObject;
    }

    impl ObjectImpl for CallLogObject {}
}

glib::wrapper! {
    pub struct CallLogObject(ObjectSubclass<imp::CallLogObject>);
}

impl CallLogObject {
    pub fn new(entry: CallLogEntry) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().entry.borrow_mut() = entry;
        obj
    }

    pub fn entry(&self) -> CallLogEntry {
        self.imp().entry.borrow().clone()
    }

    pub fn id(&self) -> String {
        self.imp().entry.borrow().id.clone()
    }

    pub fn date_ms(&self) -> u64 {
        self.imp().entry.borrow().date_ms
    }
}

/// Make `store` hold exactly `merged` (in order). Unchanged entries keep
/// their objects (and therefore their rows); changed ones are replaced in
/// place; moved ones are moved; new ones inserted.
pub fn reconcile_call_log(store: &gio::ListStore, merged: &[CallLogEntry]) {
    let item = |i: u32| store.item(i).and_downcast::<CallLogObject>();
    for (i, want) in merged.iter().enumerate() {
        let i = i as u32;
        match item(i) {
            Some(have) if have.id() == want.id => {
                if have.entry() != *want {
                    store.splice(i, 1, &[CallLogObject::new(want.clone())]);
                }
            }
            _ => {
                // Moved from further down (date changed)? Drop the old copy.
                if let Some(j) =
                    (i + 1..store.n_items()).find(|j| item(*j).is_some_and(|o| o.id() == want.id))
                {
                    store.remove(j);
                }
                store.insert(i, &CallLogObject::new(want.clone()));
            }
        }
    }
    let n = merged.len() as u32;
    if store.n_items() > n {
        store.splice(n, store.n_items() - n, &[] as &[CallLogObject]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::calls::merge_call_log;

    fn e(id: &str, date: u64) -> CallLogEntry {
        CallLogEntry {
            id: id.into(),
            date_ms: date,
            ..Default::default()
        }
    }

    fn ids(store: &gio::ListStore) -> Vec<String> {
        (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<CallLogObject>())
            .map(|o| o.id())
            .collect()
    }

    #[test]
    fn reconcile_keeps_objects_and_order() {
        let store = gio::ListStore::new::<CallLogObject>();
        let mut list = Vec::new();
        merge_call_log(&mut list, vec![e("a", 30), e("b", 20)]);
        reconcile_call_log(&store, &list);
        assert_eq!(ids(&store), ["a", "b"]);
        let b_obj = store.item(1).unwrap();

        // Older page (inclusive boundary) + a newer call on top.
        merge_call_log(&mut list, vec![e("b", 20), e("c", 10), e("z", 40)]);
        reconcile_call_log(&store, &list);
        assert_eq!(ids(&store), ["z", "a", "b", "c"]);
        // "b" was unchanged: same object.
        assert_eq!(store.item(2).unwrap(), b_obj);

        // A changed entry is replaced in place.
        let mut seen = e("a", 30);
        seen.new = true;
        merge_call_log(&mut list, vec![seen]);
        reconcile_call_log(&store, &list);
        assert_eq!(ids(&store), ["z", "a", "b", "c"]);
        assert!(
            store
                .item(1)
                .and_downcast::<CallLogObject>()
                .unwrap()
                .entry()
                .new
        );

        // Moves and shrinking.
        reconcile_call_log(&store, &[e("c", 50), e("z", 40)]);
        assert_eq!(ids(&store), ["c", "z"]);
    }
}
