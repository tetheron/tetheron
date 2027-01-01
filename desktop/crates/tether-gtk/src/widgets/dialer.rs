// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialer: number entry with contact autocomplete (`GetContacts`, cached on
//! the device), a 12-key keypad (long-press 0 for +), a "Call with" SIM picker
//! when the phone has more than one SIM, and the Call button (`Dial`). The
//! picker starts on the SIM last used with the number in the entry (from the
//! call log), else on the SIM the user last picked for this phone, else on
//! "Phone's default" (no SIM is sent and the phone decides).

use std::cell::{Cell, OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use tracing::debug;

use crate::application::TetherApplication;
use crate::backend::calls::{is_dialable, preferred_sim, sim_choice_label, DEFAULT_SIM};
use crate::backend::Contact;
use crate::i18n::gettext;
use crate::models::DeviceObject;
use crate::util;
use crate::widgets::avatar;

const KEYS: [(&str, &str); 12] = [
    ("1", ""),
    ("2", "ABC"),
    ("3", "DEF"),
    ("4", "GHI"),
    ("5", "JKL"),
    ("6", "MNO"),
    ("7", "PQRS"),
    ("8", "TUV"),
    ("9", "WXYZ"),
    ("*", ""),
    ("0", "+"),
    ("#", ""),
];

/// At most this many contact suggestions.
const MAX_SUGGESTIONS: usize = 4;

/// The SIM (`sub_id`) a number was last called on, if the call log knows.
type SimLookup = Box<dyn Fn(&str) -> Option<i32>>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Dialer {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub entry: gtk::Entry,
        pub match_label: gtk::Label,
        pub suggestions: gtk::ListBox,
        pub suggestions_revealer: gtk::Revealer,
        pub sim_row: gtk::Box,
        pub sim_dropdown: gtk::DropDown,
        pub sim_ids: RefCell<Vec<i32>>,
        pub sim_labels: RefCell<Vec<String>>,
        /// Set while the code moves the SIM picker.
        pub sim_updating: Cell<bool>,
        /// The user picked a SIM for the number in the entry.
        pub sim_chosen: Cell<bool>,
        /// SIM last used with a number, from the call log (set by the Calls tab).
        pub sim_lookup: RefCell<Option<SimLookup>>,
        pub call_button: gtk::Button,
        pub hint: gtk::Label,
        pub contacts: RefCell<Option<Vec<Contact>>>,
        pub contacts_loading: Cell<bool>,
        /// Set while a suggestion fills the entry (do not re-query).
        pub filling: Cell<bool>,
        pub dialing: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Dialer {
        const NAME: &'static str = "TetherDialer";
        type Type = super::Dialer;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for Dialer {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn dispose(&self) {
            if let Some(dev) = self.device.get() {
                for id in self.handlers.borrow_mut().drain(..) {
                    dev.disconnect(id);
                }
            }
        }
    }
    impl WidgetImpl for Dialer {}
    impl BinImpl for Dialer {}
}

glib::wrapper! {
    pub struct Dialer(ObjectSubclass<imp::Dialer>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Dialer {
    pub fn new(device: &DeviceObject) -> Self {
        let d: Self = glib::Object::new();
        d.imp().device.set(device.clone()).expect("fresh dialer");
        let weak = d.downgrade();
        let id = device.connect_notify_local(None, move |_, pspec| {
            if matches!(pspec.name(), "connected" | "can-dial" | "status-line") {
                if let Some(d) = weak.upgrade() {
                    d.refresh();
                }
            }
        });
        d.imp().handlers.borrow_mut().push(id);
        let weak = d.downgrade();
        let id = device.connect_contacts_changed(move |_| {
            if let Some(d) = weak.upgrade() {
                *d.imp().contacts.borrow_mut() = None;
            }
        });
        d.imp().handlers.borrow_mut().push(id);
        d.refresh();
        d
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.add_css_class("dialer");

        // --- Number entry ------------------------------------------------------
        imp.entry
            .set_placeholder_text(Some(&gettext("Name or number")));
        imp.entry.set_input_purpose(gtk::InputPurpose::Phone);
        gtk::prelude::EntryExt::set_alignment(&imp.entry, 0.5);
        imp.entry.add_css_class("dialer-number");
        imp.entry.add_css_class("flat");
        imp.entry
            .set_secondary_icon_name(Some("edit-clear-symbolic"));
        imp.entry
            .set_secondary_icon_tooltip_text(Some(&gettext("Delete the last digit")));
        imp.entry.set_secondary_icon_sensitive(false);
        imp.entry.connect_icon_press(move |e, pos| {
            if pos == gtk::EntryIconPosition::Secondary {
                let mut text = e.text().to_string();
                text.pop();
                e.set_text(&text);
                e.set_position(-1);
            }
        });
        let dialer = self.clone();
        imp.entry.connect_changed(move |_| dialer.text_changed());
        let dialer = self.clone();
        imp.entry.connect_activate(move |_| {
            // A single suggestion for a name query wins; otherwise dial.
            let d = dialer.imp();
            if d.suggestions_revealer.reveals_child() {
                if let Some(row) = d.suggestions.row_at_index(0) {
                    if !is_dialable(&d.entry.text()) {
                        row.activate();
                        return;
                    }
                }
            }
            dialer.dial();
        });
        root.append(&imp.entry);

        imp.match_label.add_css_class("dim-label");
        imp.match_label
            .set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.match_label.set_height_request(18);
        root.append(&imp.match_label);

        // --- Contact suggestions ------------------------------------------------
        imp.suggestions.add_css_class("boxed-list");
        imp.suggestions.set_selection_mode(gtk::SelectionMode::None);
        let dialer = self.clone();
        imp.suggestions.connect_row_activated(move |_, row| {
            let name = row.widget_name();
            if let Some((label, number)) = name.split_once('\u{1f}') {
                dialer.fill(number, label);
            }
        });
        imp.suggestions_revealer
            .set_transition_type(gtk::RevealerTransitionType::SlideDown);
        imp.suggestions_revealer.set_child(Some(&imp.suggestions));
        imp.suggestions_revealer.set_reveal_child(false);
        root.append(&imp.suggestions_revealer);

        // --- Keypad ----------------------------------------------------------------
        let grid = gtk::Grid::new();
        grid.set_row_spacing(8);
        grid.set_column_spacing(16);
        grid.set_halign(gtk::Align::Center);
        grid.add_css_class("keypad");
        for (i, (digit, letters)) in KEYS.iter().enumerate() {
            let button = gtk::Button::new();
            button.add_css_class("keypad-key");
            button.add_css_class("circular");
            let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
            content.set_valign(gtk::Align::Center);
            let d = gtk::Label::new(Some(digit));
            d.add_css_class("keypad-digit");
            content.append(&d);
            let l = gtk::Label::new(Some(letters));
            l.add_css_class("keypad-letters");
            content.append(&l);
            button.set_child(Some(&content));
            // Translators: tooltip of the 0 key of the dial pad; holding
            // the key down types a plus sign.
            button.set_tooltip_text(
                (*digit == "0")
                    .then(|| gettext("0 (hold for +)"))
                    .as_deref(),
            );
            let dialer = self.clone();
            let digit_s = (*digit).to_owned();
            button.connect_clicked(move |_| dialer.press(&digit_s));
            if *digit == "0" {
                let long = gtk::GestureLongPress::new();
                let dialer = self.clone();
                let b = button.clone();
                long.connect_pressed(move |g, _, _| {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    dialer.press("+");
                    // Swallow the click that follows the long press.
                    b.set_sensitive(false);
                    let b = b.clone();
                    glib::timeout_add_local_once(Duration::from_millis(250), move || {
                        b.set_sensitive(true)
                    });
                });
                button.add_controller(long);
            }
            grid.attach(&button, (i % 3) as i32, (i / 3) as i32, 1, 1);
        }
        root.append(&grid);

        // --- SIM picker + Call ----------------------------------------------------
        imp.sim_row.set_orientation(gtk::Orientation::Horizontal);
        imp.sim_row.set_spacing(8);
        imp.sim_row.set_halign(gtk::Align::Center);
        imp.sim_row.add_css_class("dialer-sim");
        // Translators: label before the list of SIM cards in the dialer
        // ("call with this SIM").
        let sim_caption = gtk::Label::new(Some(&gettext("Call with")));
        sim_caption.add_css_class("dim-label");
        imp.sim_row.append(&sim_caption);
        imp.sim_dropdown
            .set_tooltip_text(Some(&gettext("The SIM that places the call")));
        imp.sim_dropdown
            .update_relation(&[gtk::accessible::Relation::LabelledBy(&[
                sim_caption.upcast_ref()
            ])]);
        let dialer = self.clone();
        imp.sim_dropdown.connect_selected_notify(move |_| {
            let imp = dialer.imp();
            if imp.sim_updating.get() {
                return;
            }
            // The user's pick stays for this number and is where the picker
            // starts next time on this phone.
            imp.sim_chosen.set(true);
            let sub_id = dialer.selected_sub_id();
            let id = dialer.device().id();
            TetherApplication::default().update_config(|c| {
                // Picking the phone's default forgets the remembered SIM.
                if sub_id < 0 {
                    c.call_sim.remove(&id);
                } else {
                    c.call_sim.insert(id, sub_id);
                }
            });
        });
        imp.sim_row.append(&imp.sim_dropdown);
        imp.sim_row.set_visible(false);
        root.append(&imp.sim_row);

        imp.call_button.set_icon_name("call-start-symbolic");
        imp.call_button.add_css_class("circular");
        imp.call_button.add_css_class("call-accept");
        imp.call_button.add_css_class("dialer-call");
        imp.call_button.set_halign(gtk::Align::Center);
        // Translators: verb; tooltip of the button that places the call.
        imp.call_button.set_tooltip_text(Some(&gettext("Call")));
        let dialer = self.clone();
        imp.call_button.connect_clicked(move |_| dialer.dial());
        root.append(&imp.call_button);

        imp.hint.add_css_class("caption");
        imp.hint.add_css_class("dim-label");
        imp.hint.set_wrap(true);
        imp.hint.set_justify(gtk::Justification::Center);
        imp.hint.set_visible(false);
        root.append(&imp.hint);

        self.set_child(Some(&root));
    }

    fn press(&self, key: &str) {
        let imp = self.imp();
        let pos = imp.entry.position();
        let mut pos_i = pos;
        imp.entry.insert_text(key, &mut pos_i);
        imp.entry.set_position(pos_i);
        imp.entry.grab_focus_without_selecting();
        imp.entry.set_position(pos_i);
    }

    /// Put a number into the entry (e.g. "Call back" from a notification).
    pub fn set_number(&self, number: &str) {
        let label = self
            .contact_for(number)
            .map(|c| c.display_name)
            .unwrap_or_default();
        self.fill(number, &label);
    }

    /// Focus the number entry.
    pub fn focus(&self) {
        self.imp().entry.grab_focus_without_selecting();
        self.imp().entry.set_position(-1);
    }

    fn fill(&self, number: &str, label: &str) {
        let imp = self.imp();
        imp.filling.set(true);
        imp.entry.set_text(number);
        imp.entry.set_position(-1);
        imp.filling.set(false);
        imp.suggestions_revealer.set_reveal_child(false);
        imp.match_label.set_text(label);
        imp.sim_chosen.set(false);
        self.preselect_sim();
        self.update_call_state();
        imp.call_button.grab_focus();
    }

    fn text_changed(&self) {
        let imp = self.imp();
        imp.entry
            .set_secondary_icon_sensitive(!imp.entry.text().is_empty());
        self.update_call_state();
        if imp.filling.get() {
            return;
        }
        let text = imp.entry.text().to_string();
        if text.trim().is_empty() {
            imp.sim_chosen.set(false);
        }
        self.preselect_sim();
        imp.match_label.set_text(
            &self
                .contact_for(&text)
                .map(|c| c.display_name)
                .unwrap_or_default(),
        );
        self.update_suggestions(&text);
    }

    fn update_call_state(&self) {
        let imp = self.imp();
        let d = self.device().snapshot();
        let text = imp.entry.text();
        let ready = d.connected && d.can_dial && !imp.dialing.get();
        imp.call_button.set_sensitive(ready && is_dialable(&text));
        imp.call_button.set_tooltip_text(Some(&if !d.connected {
            gettext("The phone is not connected")
        } else if !d.can_dial {
            gettext("The phone does not allow Tetheron to place calls (grant the Phone permission)")
        } else if !is_dialable(&text) {
            gettext("Enter a number to call")
        } else {
            // Translators: verb; tooltip of the button that places the call.
            gettext("Call")
        }));
    }

    /// The Calls tab tells the dialer which SIM a number was last called on.
    pub fn set_sim_lookup<F: Fn(&str) -> Option<i32> + 'static>(&self, f: F) {
        *self.imp().sim_lookup.borrow_mut() = Some(Box::new(f));
        self.preselect_sim();
    }

    /// Put the picker on the SIM last used with the number in the entry,
    /// else on the SIM last picked for this phone. A SIM the user picked for
    /// this number stays.
    pub fn preselect_sim(&self) {
        let imp = self.imp();
        if imp.sim_chosen.get() {
            return;
        }
        let d = self.device().snapshot();
        let number = imp.entry.text();
        let for_number = imp
            .sim_lookup
            .borrow()
            .as_ref()
            .filter(|_| is_dialable(&number))
            .and_then(|f| f(&number));
        let remembered = TetherApplication::default()
            .config()
            .call_sim
            .get(&d.id)
            .copied();
        // Nothing known: the phone's default, not a SIM picked for the user.
        self.select_sim(preferred_sim(&d.sims, &[for_number, remembered]).unwrap_or(DEFAULT_SIM));
    }

    /// Move the picker to `sub_id`; a SIM that is not listed, like a
    /// negative id, selects "Phone's default" (entry 0).
    fn select_sim(&self, sub_id: i32) {
        let imp = self.imp();
        let index = imp
            .sim_ids
            .borrow()
            .iter()
            .position(|id| *id == sub_id)
            .unwrap_or(0);
        if imp.sim_dropdown.selected() != index as u32 {
            imp.sim_updating.set(true);
            imp.sim_dropdown.set_selected(index as u32);
            imp.sim_updating.set(false);
        }
    }

    /// Re-evaluate SIMs and availability from the device.
    pub fn refresh(&self) {
        let imp = self.imp();
        let d = self.device().snapshot();
        // Entry 0 sends no SIM: the phone uses its default for calls.
        let mut ids = vec![DEFAULT_SIM];
        ids.extend(d.sims.iter().map(|s| s.sub_id));
        // Translators: entry of a SIM list: the phone picks the SIM it uses
        // by default.
        let mut labels = vec![gettext("Phone's default")];
        labels.extend((0..d.sims.len()).map(|i| sim_choice_label(&d.sims, i)));
        if *imp.sim_ids.borrow() != ids || *imp.sim_labels.borrow() != labels {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let keep = self.selected_sub_id();
            imp.sim_updating.set(true);
            imp.sim_dropdown
                .set_model(Some(&gtk::StringList::new(&refs)));
            *imp.sim_ids.borrow_mut() = ids;
            *imp.sim_labels.borrow_mut() = labels;
            imp.sim_updating.set(false);
            if imp.sim_chosen.get() {
                self.select_sim(keep);
            } else {
                self.preselect_sim();
            }
        }
        imp.sim_row.set_visible(d.sims.len() > 1);
        let hint = if !d.connected {
            gettext("Connect the phone to place calls.")
        } else if !d.can_dial {
            gettext("The phone has not granted Tetheron permission to place calls.")
        } else {
            String::new()
        };
        imp.hint.set_text(&hint);
        imp.hint.set_visible(!hint.is_empty());
        self.update_call_state();
    }

    fn selected_sub_id(&self) -> i32 {
        let imp = self.imp();
        let ids = imp.sim_ids.borrow();
        // Nothing selected or no SIM info: the phone uses its default.
        ids.get(imp.sim_dropdown.selected() as usize)
            .copied()
            .unwrap_or(DEFAULT_SIM)
    }

    fn dial(&self) {
        let imp = self.imp();
        let number = imp.entry.text().trim().to_owned();
        if !is_dialable(&number) || !imp.call_button.is_sensitive() {
            return;
        }
        imp.dialing.set(true);
        self.update_call_state();
        let dialer = self.clone();
        TetherApplication::default().dial(
            &self.device(),
            &number,
            self.selected_sub_id(),
            move |ok| {
                let imp = dialer.imp();
                imp.dialing.set(false);
                if ok {
                    imp.sim_chosen.set(false);
                    imp.filling.set(true);
                    imp.entry.set_text("");
                    imp.filling.set(false);
                    imp.match_label.set_text("");
                    imp.suggestions_revealer.set_reveal_child(false);
                }
                dialer.update_call_state();
            },
        );
    }

    // ------------------------------------------------------------------
    // Contacts
    // ------------------------------------------------------------------

    fn ensure_contacts(&self) {
        let imp = self.imp();
        if imp.contacts.borrow().is_some() || imp.contacts_loading.get() {
            return;
        }
        let dev = self.device();
        if !dev.has_capability("contacts") {
            *imp.contacts.borrow_mut() = Some(Vec::new());
            return;
        }
        if let Some(cached) = dev.contacts() {
            *imp.contacts.borrow_mut() = Some(cached);
            return;
        }
        imp.contacts_loading.set(true);
        let backend = TetherApplication::default().backend();
        let dialer = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.get_contacts(&dev.id()).await;
            let imp = dialer.imp();
            imp.contacts_loading.set(false);
            match result {
                Ok(list) => {
                    dev.set_contacts(list.clone());
                    *imp.contacts.borrow_mut() = Some(list);
                    let text = imp.entry.text().to_string();
                    dialer.update_suggestions(&text);
                }
                Err(e) => {
                    debug!("GetContacts failed: {e}");
                    *imp.contacts.borrow_mut() = Some(Vec::new());
                }
            }
        });
    }

    fn contact_for(&self, number: &str) -> Option<Contact> {
        let norm = util::normalize_address(number);
        if norm.len() < 3 || !norm.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        self.imp().contacts.borrow().as_ref().and_then(|list| {
            list.iter()
                .find(|c| {
                    c.phones
                        .iter()
                        .any(|(_, n)| util::normalize_address(n) == norm)
                })
                .cloned()
        })
    }

    fn update_suggestions(&self, text: &str) {
        let imp = self.imp();
        imp.suggestions.remove_all();
        let query = text.trim().to_lowercase();
        let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let has_letters = query.chars().any(|c| c.is_alphabetic());
        if query.is_empty() || (!has_letters && digits.len() < 2) {
            imp.suggestions_revealer.set_reveal_child(false);
            return;
        }
        self.ensure_contacts();
        let contacts = imp.contacts.borrow().clone().unwrap_or_default();
        let hits = contact_matches(&contacts, &query, MAX_SUGGESTIONS);
        // Exact number match: the label under the entry says it all.
        let exact = hits.len() == 1 && util::normalize_address(&hits[0].2) == digits;
        for (name, kind, number, photo) in hits.iter().filter(|_| !exact) {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(name))
                .subtitle(glib::markup_escape_text(&if kind.is_empty() {
                    number.clone()
                } else {
                    format!("{kind} · {number}")
                }))
                .activatable(true)
                .build();
            row.add_prefix(&avatar::make(32, name, photo, false));
            row.set_widget_name(&format!("{name}\u{1f}{number}"));
            imp.suggestions.append(&row);
        }
        imp.suggestions_revealer
            .set_reveal_child(imp.suggestions.row_at_index(0).is_some());
    }
}

/// Contacts whose name contains `query` or whose number contains its digits:
/// `(name, phone type, number, photo)`, at most `max`.
pub fn contact_matches(
    contacts: &[Contact],
    query: &str,
    max: usize,
) -> Vec<(String, String, String, String)> {
    let query = query.trim().to_lowercase();
    let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
    let has_letters = query.chars().any(|c| c.is_alphabetic());
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    for c in contacts {
        let name_match = has_letters && c.display_name.to_lowercase().contains(&query);
        for (kind, number) in &c.phones {
            let number_match = !has_letters
                && digits.len() >= 2
                && util::normalize_address(number).contains(&digits);
            if name_match || number_match {
                out.push((
                    c.display_name.clone(),
                    kind.clone(),
                    number.clone(),
                    c.photo_path.clone(),
                ));
                if out.len() >= max {
                    return out;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_names_and_digits() {
        let contacts = vec![
            Contact {
                display_name: "Ada Lovelace".into(),
                phones: vec![
                    ("mobile".into(), "+45 11 22 33 44".into()),
                    ("work".into(), "+45 55 66 77 88".into()),
                ],
                ..Default::default()
            },
            Contact {
                display_name: "Grace Hopper".into(),
                phones: vec![("mobile".into(), "+1 202 555 0101".into())],
                ..Default::default()
            },
        ];
        let by_name = contact_matches(&contacts, "ada", 4);
        assert_eq!(by_name.len(), 2);
        assert_eq!(by_name[0].1, "mobile");
        let by_digits = contact_matches(&contacts, "5550", 4);
        assert_eq!(by_digits.len(), 1);
        assert_eq!(by_digits[0].0, "Grace Hopper");
        assert!(contact_matches(&contacts, "1", 4).is_empty());
        assert_eq!(contact_matches(&contacts, "a", 1).len(), 1);
        assert!(contact_matches(&contacts, "", 4).is_empty());
    }
}
