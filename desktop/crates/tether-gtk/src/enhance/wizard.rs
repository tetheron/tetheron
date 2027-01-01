// SPDX-License-Identifier: GPL-3.0-or-later
//! Set-up wizard for the phone screen (enhanced tier):
//!
//! 1. **intro**: what this is and what it grants the PC (an adb shell on the
//!    phone, said plainly), and whether adb is installed.
//! 2. **phone**: enabling Developer options and Wireless debugging (Samsung
//!    steps, Auto Blocker note); choice between Wi-Fi pairing and USB.
//! 3. **pair**: the QR code from `StartAdbPairing` for the phone's "Pair
//!    device with QR code", live progress from `AdbPairingChanged`, and the
//!    six-digit code fallback (`PairAdbWithCode`).
//! 4. **progress**: linking and starting the helper (`SetUpEnhanced` for the
//!    USB path), following `EnhancedState`.
//! 5. **grants**: `GetGrants` as a list with a switch per item and
//!    "Allow all" (`ApplyGrants`).
//! 6. **done**: "Open phone screen".
//!
//! Every failure has a retry on the page where it happened.

use std::cell::{Cell, OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use tracing::{debug, warn};

use crate::application::TetherApplication;
use crate::backend::enhance::{
    enhanced_status, grant_text, merge_grants, missing_grants, normalize_pairing_code, AdbQrPayload,
};
use crate::backend::{AdbPairingStage, AdbState, EnhancedCaps, EnhancedState, GrantItem};
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::models::DeviceObject;
use crate::widgets::QrPaintable;

/// Where the wizard opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WizardStart {
    #[default]
    Intro,
    /// Straight to the permissions list (the phone is already set up).
    Grants,
}

/// After pairing reports `done`, how long to wait for the daemon to link the
/// phone by itself before asking for it with `SetUpEnhanced`.
const LINK_GRACE: Duration = Duration::from_secs(3);
/// When the progress page offers a retry although nothing failed outright.
const PROGRESS_TIMEOUT: Duration = Duration::from_secs(40);

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct EnhancedWizard {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub nav: adw::NavigationView,

        // intro
        pub adb_banner: adw::Banner,
        pub intro_continue: gtk::Button,

        // pair
        pub qr_picture: gtk::Picture,
        pub qr_spinner: gtk::Spinner,
        pub pair_status: gtk::Label,
        pub pair_spinner: gtk::Spinner,
        pub pair_retry: gtk::Button,
        pub code_toggle: gtk::Button,
        pub code_group: adw::PreferencesGroup,
        pub code_row: adw::EntryRow,
        /// We called `StartAdbPairing` and it has not finished.
        pub pairing: Cell<bool>,
        pub pair_generation: Cell<u32>,

        // progress
        pub progress_page: adw::StatusPage,
        pub progress_spinner: gtk::Spinner,
        pub progress_retry: gtk::Button,
        /// The progress page is following `EnhancedState`.
        pub waiting: Cell<bool>,
        pub wait_generation: Cell<u32>,

        // grants
        pub grants_group: adw::PreferencesGroup,
        pub grants_rows: RefCell<Vec<adw::ActionRow>>,
        pub grants: RefCell<Vec<GrantItem>>,
        pub grants_status: gtk::Label,
        pub grants_spinner: gtk::Spinner,
        pub grants_all: gtk::Button,
        pub grants_retry: gtk::Button,
        pub grants_busy: Cell<bool>,

        // done
        pub open_mirror: gtk::Button,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EnhancedWizard {
        const NAME: &'static str = "TetherEnhancedWizard";
        type Type = super::EnhancedWizard;
        type ParentType = adw::Dialog;
    }

    impl ObjectImpl for EnhancedWizard {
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
    impl WidgetImpl for EnhancedWizard {}
    impl AdwDialogImpl for EnhancedWizard {
        fn closed(&self) {
            self.obj().cancel_pairing();
            self.waiting.set(false);
            self.parent_closed();
        }
    }
}

glib::wrapper! {
    pub struct EnhancedWizard(ObjectSubclass<imp::EnhancedWizard>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

/// A page: header bar on top, scrolling clamped content, tag for navigation.
fn page(tag: &str, title: &str, content: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let clamp = adw::Clamp::builder()
        .maximum_size(520)
        .child(content)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(18)
        .margin_end(18)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&clamp)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&scroller));
    adw::NavigationPage::builder()
        .tag(tag)
        .title(title)
        .child(&view)
        .build()
}

fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 18)
}

fn heading(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("title-2");
    l.set_wrap(true);
    l.set_justify(gtk::Justification::Center);
    l
}

fn body(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_wrap(true);
    l.set_xalign(0.0);
    l
}

fn info_row(icon: &str, title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .subtitle_lines(0)
        .build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row
}

fn step_row(number: u32, title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .subtitle_lines(0)
        .build();
    let badge = gtk::Label::new(Some(&number.to_string()));
    badge.add_css_class("step-number");
    badge.set_valign(gtk::Align::Center);
    row.add_prefix(&badge);
    row
}

fn pill(label: &str, suggested: bool) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    b.add_css_class("pill");
    if suggested {
        b.add_css_class("suggested-action");
    }
    b.set_halign(gtk::Align::Center);
    b
}

impl EnhancedWizard {
    pub fn new(device: &DeviceObject, start: WizardStart) -> Self {
        let dialog: Self = glib::Object::builder()
            .property("title", gettext("Phone screen"))
            .property("content-width", 520)
            .property("content-height", 680)
            .build();
        let imp = dialog.imp();
        imp.device.set(device.clone()).expect("fresh dialog");
        let weak = dialog.downgrade();
        let id = device.connect_enhanced_changed(move |_| {
            if let Some(d) = weak.upgrade() {
                d.state_changed();
            }
        });
        imp.handlers.borrow_mut().push(id);
        dialog.daemon_changed();
        if start == WizardStart::Grants && device.snapshot().enhanced_state == EnhancedState::Ready
        {
            imp.nav.replace_with_tags(&["grants"]);
            dialog.load_grants();
        }
        dialog
    }

    pub fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        imp.nav.add(&self.build_intro());
        imp.nav.add(&self.build_phone());
        imp.nav.add(&self.build_pair());
        imp.nav.add(&self.build_progress());
        imp.nav.add(&self.build_grants());
        imp.nav.add(&self.build_done());
        // Going back from the QR page stops the pairing.
        let weak = self.downgrade();
        imp.nav.connect_popped(move |_, page| {
            let Some(d) = weak.upgrade() else { return };
            match page.tag().as_deref() {
                Some("pair") => d.cancel_pairing(),
                Some("progress") => d.imp().waiting.set(false),
                _ => {}
            }
        });
        self.set_child(Some(&imp.nav));
    }

    // ---------------------------------------------------------------------
    // 1. Intro
    // ---------------------------------------------------------------------

    fn build_intro(&self) -> adw::NavigationPage {
        let imp = self.imp();
        let col = column();
        let icon = gtk::Image::from_icon_name("video-display-symbolic");
        icon.set_pixel_size(64);
        icon.add_css_class("enhanced-wizard-icon");
        col.append(&icon);
        col.append(&heading(&gettext("See and control your phone from here")));
        col.append(&body(&gettext(
            "Tetheron can show your phone's screen in a window on this computer and let you use \
             it with the mouse and keyboard. It can also turn on the permissions the Tetheron app \
             needs, without tapping through Android's settings.",
        )));

        let grants = adw::PreferencesGroup::builder()
            .title(gettext("What you are allowing"))
            .build();
        grants.add(&info_row(
            "utilities-terminal-symbolic",
            &gettext("A developer connection to the phone"),
            &gettext(
                "This uses Android's debugging tool, adb. It gives this computer a command line \
             (a “shell”) on the phone. Tetheron uses it to start a small helper that captures \
             the screen and passes on your clicks and typing.",
            ),
        ));
        grants.add(&info_row(
            "dialog-warning-symbolic",
            &gettext("This is a lot of access"),
            &gettext(
                "Through that connection a computer can see the screen, type, install apps and \
             change settings on the phone. Only set this up on a computer you trust and keep \
             to yourself.",
            ),
        ));
        grants.add(&info_row(
            "edit-undo-symbolic",
            &gettext("You can take it back"),
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext(
                "On the phone, open Settings → Developer options and turn off Wireless debugging \
             and USB debugging, or choose “Revoke USB debugging authorisations”.",
            ),
        ));
        col.append(&grants);

        imp.adb_banner
            .set_button_label(Some(&gettext("Check again")));
        let weak = self.downgrade();
        imp.adb_banner.connect_button_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.recheck_adb();
            }
        });
        col.append(&imp.adb_banner);

        imp.intro_continue.set_label(&gettext("Continue"));
        imp.intro_continue.add_css_class("pill");
        imp.intro_continue.add_css_class("suggested-action");
        imp.intro_continue.set_halign(gtk::Align::Center);
        let weak = self.downgrade();
        imp.intro_continue.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.imp().nav.push_by_tag("phone");
            }
        });
        col.append(&imp.intro_continue);
        page("intro", &gettext("Phone screen"), &col)
    }

    /// Reflect `AdbState` on the intro page.
    pub fn daemon_changed(&self) {
        let imp = self.imp();
        let info = TetherApplication::default()
            .daemon_info()
            .unwrap_or_default();
        let ready = info.adb_state == AdbState::Ready;
        imp.intro_continue.set_sensitive(ready);
        imp.adb_banner.set_revealed(!ready);
        if !ready {
            let mut text = info.adb_state.summary(&info.adb_version);
            if matches!(info.adb_state, AdbState::Missing | AdbState::TooOld) {
                // Translators: {status} says what is wrong with the adb tool, for
                // example "adb is not installed"; "adb" is a package name.
                text = gettext_f(
                    "{status}. Install the “adb” package, then check again.",
                    &[("status", &text)],
                );
            }
            imp.adb_banner.set_title(&text);
        }
    }

    fn recheck_adb(&self) {
        let app = TetherApplication::default();
        let backend = app.backend();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            match backend.daemon_info().await {
                Ok(info) => {
                    app.set_daemon_info(info);
                    dialog.daemon_changed();
                }
                Err(e) => warn!("cannot read the daemon properties: {e}"),
            }
        });
    }

    // ---------------------------------------------------------------------
    // 2. Prepare the phone
    // ---------------------------------------------------------------------

    fn build_phone(&self) -> adw::NavigationPage {
        let col = column();
        col.append(&heading(&gettext("Get the phone ready")));
        let steps = adw::PreferencesGroup::builder()
            .description(gettext(
                "These steps are for Samsung phones; other phones name them slightly differently.",
            ))
            .build();
        steps.add(&step_row(
            1,
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext("Turn on Developer options"),
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext(
                "Settings → About phone → Software information, then tap “Build number” seven \
             times and enter your PIN.",
            ),
        ));
        steps.add(&step_row(
            2,
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext("Turn on Wireless debugging"),
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext(
                "Settings → Developer options → Wireless debugging. The phone must be on the same \
             Wi-Fi network as this computer. Choose “Always allow on this network” if asked.",
            ),
        ));
        steps.add(&step_row(
            3,
            &gettext("Keep that screen open"),
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext("The next step pairs the phone from the Wireless debugging screen."),
        ));
        col.append(&steps);

        let notes = adw::PreferencesGroup::new();
        notes.add(&info_row(
            "security-high-symbolic",
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext("Auto Blocker"),
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext(
                "Samsung's Auto Blocker can stop debugging, above all over USB. If debugging \
             cannot be switched on or set-up is refused, turn off Settings → Security and \
             privacy → Auto Blocker and try again.",
            ),
        ));
        notes.add(&info_row(
            "view-refresh-symbolic",
            &gettext("After a restart"),
            // Translators: the settings named here ("Developer options", "Wireless
            // debugging", "USB debugging", menu paths, quoted items) are Android's;
            // use Android's wording in your language.
            &gettext(
                "Samsung phones switch Wireless debugging off when they restart. Tetheron tells \
             you when that happens and, once you allow it in the last step, turns it back \
             on by itself.",
            ),
        ));
        col.append(&notes);

        let wifi = pill(&gettext("Pair over Wi-Fi"), true);
        let weak = self.downgrade();
        wifi.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.imp().nav.push_by_tag("pair");
                d.start_pairing();
            }
        });
        col.append(&wifi);

        let usb = pill(&gettext("The phone is connected by USB"), false);
        // Translators: "USB debugging" is the name of an Android setting; use
        // Android's wording in your language.
        usb.set_tooltip_text(Some(&gettext(
            "Use this when USB debugging is on, the cable is plugged in and you allowed this \
             computer on the phone",
        )));
        let weak = self.downgrade();
        usb.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.imp().nav.push_by_tag("progress");
                d.set_up(true);
            }
        });
        col.append(&usb);
        page("phone", &gettext("On the phone"), &col)
    }

    // ---------------------------------------------------------------------
    // 3. Pair
    // ---------------------------------------------------------------------

    fn build_pair(&self) -> adw::NavigationPage {
        let imp = self.imp();
        let col = column();
        col.append(&heading(&gettext("Scan this code with the phone")));
        // Translators: "Wireless debugging" and "Pair device with QR code" are
        // names in Android's settings; use Android's wording in your language.
        let hint = body(&gettext(
            "On the Wireless debugging screen, tap “Pair device with QR code” and point the \
             camera at this code.",
        ));
        hint.set_justify(gtk::Justification::Center);
        hint.set_xalign(0.5);
        col.append(&hint);

        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("qr-frame");
        frame.set_halign(gtk::Align::Center);
        imp.qr_picture.set_can_shrink(true);
        imp.qr_picture.set_content_fit(gtk::ContentFit::Contain);
        imp.qr_picture.set_size_request(320, 320);
        imp.qr_spinner.set_size_request(48, 48);
        imp.qr_spinner.set_halign(gtk::Align::Center);
        imp.qr_spinner.set_valign(gtk::Align::Center);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&imp.qr_picture));
        overlay.add_overlay(&imp.qr_spinner);
        frame.append(&overlay);
        col.append(&frame);

        let status = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        status.set_halign(gtk::Align::Center);
        status.append(&imp.pair_spinner);
        imp.pair_status.set_wrap(true);
        imp.pair_status.set_justify(gtk::Justification::Center);
        status.append(&imp.pair_status);
        col.append(&status);

        imp.pair_retry.set_label(&gettext("Try again"));
        imp.pair_retry.add_css_class("pill");
        imp.pair_retry.add_css_class("suggested-action");
        imp.pair_retry.set_halign(gtk::Align::Center);
        imp.pair_retry.set_visible(false);
        let weak = self.downgrade();
        imp.pair_retry.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.start_pairing();
            }
        });
        col.append(&imp.pair_retry);

        imp.code_toggle
            .set_label(&gettext("Use a pairing code instead"));
        imp.code_toggle.add_css_class("flat");
        imp.code_toggle.set_halign(gtk::Align::Center);
        let weak = self.downgrade();
        imp.code_toggle.connect_clicked(move |b| {
            if let Some(d) = weak.upgrade() {
                b.set_visible(false);
                d.imp().code_group.set_visible(true);
                d.imp().code_row.grab_focus();
            }
        });
        col.append(&imp.code_toggle);

        imp.code_group.set_visible(false);
        // Translators: "Pair device with pairing code" is a name in Android's
        // settings; use Android's wording in your language.
        imp.code_group.set_description(Some(&gettext(
            "On the phone, tap “Pair device with pairing code” instead and type the six \
             digits it shows.",
        )));
        imp.code_row.set_title(&gettext("Pairing code"));
        imp.code_row.set_input_purpose(gtk::InputPurpose::Digits);
        imp.code_row.set_show_apply_button(true);
        let weak = self.downgrade();
        imp.code_row.connect_apply(move |_| {
            if let Some(d) = weak.upgrade() {
                d.submit_code();
            }
        });
        let weak = self.downgrade();
        imp.code_row.connect_entry_activated(move |_| {
            if let Some(d) = weak.upgrade() {
                d.submit_code();
            }
        });
        imp.code_group.add(&imp.code_row);
        col.append(&imp.code_group);
        // Translators: title of the wizard page where the phone is paired (verb).
        page("pair", &gettext("Pair"), &col)
    }

    fn set_pair_status(&self, text: &str, busy: bool, failed: bool) {
        let imp = self.imp();
        imp.pair_status.set_text(text);
        imp.pair_spinner.set_visible(busy);
        imp.pair_spinner.set_spinning(busy);
        imp.pair_retry.set_visible(failed);
        if failed {
            imp.pair_status.add_css_class("error");
            imp.qr_picture.set_opacity(0.25);
        } else {
            imp.pair_status.remove_css_class("error");
        }
    }

    /// `StartAdbPairing()` and show its QR payload.
    fn start_pairing(&self) {
        let imp = self.imp();
        let generation = imp.pair_generation.get().wrapping_add(1);
        imp.pair_generation.set(generation);
        imp.pairing.set(true);
        imp.qr_picture.set_paintable(gtk::gdk::Paintable::NONE);
        imp.qr_picture.set_opacity(1.0);
        imp.qr_spinner.set_visible(true);
        imp.qr_spinner.set_spinning(true);
        imp.code_row.set_sensitive(true);
        self.set_pair_status(&gettext("Preparing…"), false, false);

        let backend = TetherApplication::default().backend();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.start_adb_pairing().await;
            let imp = dialog.imp();
            if imp.pair_generation.get() != generation {
                return; // superseded
            }
            imp.qr_spinner.set_spinning(false);
            imp.qr_spinner.set_visible(false);
            match result {
                Ok((payload, service)) => {
                    debug!(%service, "adb pairing started");
                    let paintable = AdbQrPayload::parse(&payload)
                        .and_then(|_| QrPaintable::new(payload.trim()));
                    match paintable {
                        Some(p) => {
                            imp.qr_picture.set_paintable(Some(&p));
                            if imp.pairing.get()
                                && imp.pair_status.text().as_str() == gettext("Preparing…").as_str()
                            {
                                dialog.set_pair_status(
                                    &AdbPairingStage::Waiting.status(""),
                                    true,
                                    false,
                                );
                            }
                        }
                        None => {
                            warn!("StartAdbPairing returned an unusable QR payload");
                            imp.code_toggle.set_visible(false);
                            imp.code_group.set_visible(true);
                            dialog.set_pair_status(
                                &gettext(
                                    "The QR code could not be made. Use the pairing code below.",
                                ),
                                false,
                                false,
                            );
                        }
                    }
                }
                Err(e) => {
                    imp.pairing.set(false);
                    dialog.set_pair_status(
                        &gettext_f("Pairing could not start: {error}", &[("error", &e)]),
                        false,
                        true,
                    );
                }
            }
        });
    }

    /// `PairAdbWithCode(code)`.
    fn submit_code(&self) {
        let imp = self.imp();
        let Some(code) = normalize_pairing_code(&imp.code_row.text()) else {
            imp.code_row.add_css_class("error");
            self.set_pair_status(&gettext("The pairing code has six digits."), false, false);
            return;
        };
        imp.code_row.remove_css_class("error");
        imp.code_row.set_sensitive(false);
        self.set_pair_status(&gettext("Pairing with the code…"), true, false);
        let backend = TetherApplication::default().backend();
        let dialog = self.clone();
        let generation = imp.pair_generation.get();
        glib::spawn_future_local(async move {
            let result = backend.pair_adb_with_code(&code).await;
            let imp = dialog.imp();
            if imp.pair_generation.get() != generation {
                return;
            }
            imp.code_row.set_sensitive(true);
            if let Err(e) = result {
                // The QR stays valid; only the code attempt failed.
                dialog.set_pair_status(
                    &gettext_f("That did not work: {error}", &[("error", &e)]),
                    false,
                    false,
                );
                imp.code_row.add_css_class("error");
            }
        });
    }

    /// `CancelAdbPairing()` if we started one that is still running.
    fn cancel_pairing(&self) {
        let imp = self.imp();
        imp.pair_generation
            .set(imp.pair_generation.get().wrapping_add(1));
        if !imp.pairing.replace(false) {
            return;
        }
        let backend = TetherApplication::default().backend();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.cancel_adb_pairing().await {
                debug!("CancelAdbPairing failed: {e}");
            }
        });
    }

    /// `AdbPairingChanged(stage, detail)`.
    pub fn pairing_changed(&self, stage: AdbPairingStage, detail: &str) {
        let imp = self.imp();
        if !imp.pairing.get() {
            return; // someone else's pairing (tether-cli)
        }
        match stage {
            // Our own `CancelAdbPairing` reports itself like this.
            AdbPairingStage::Failed if detail.trim() == "cancelled" => {}
            // `done` names the device that was linked.
            AdbPairingStage::Done
                if !detail.trim().is_empty() && detail.trim() != self.device().id() =>
            {
                imp.pairing.set(false);
                let other = TetherApplication::default()
                    .device_by_id(detail.trim())
                    .map(|d| d.name());
                let wanted = self.device().name();
                let text = match other {
                    // Translators: {other} and {device} are names of phones.
                    Some(other) => gettext_f(
                        "That paired {other}, not {device}. Scan the code with the right phone.",
                        &[("other", &other), ("device", &wanted)],
                    ),
                    // Translators: {device} is the name of a phone.
                    None => gettext_f(
                        "That paired another phone, not {device}. Scan the code with the right phone.",
                        &[("device", &wanted)],
                    ),
                };
                self.set_pair_status(&text, false, true);
            }
            AdbPairingStage::Done => {
                imp.pairing.set(false);
                self.set_pair_status(&stage.status(detail), false, false);
                imp.nav.replace_with_tags(&["intro", "phone", "progress"]);
                self.set_up(false);
            }
            AdbPairingStage::Failed => {
                imp.pairing.set(false);
                self.set_pair_status(&stage.status(detail), false, true);
            }
            _ => {
                if stage != AdbPairingStage::Waiting {
                    imp.qr_picture.set_opacity(0.25);
                }
                self.set_pair_status(&stage.status(detail), true, false);
            }
        }
    }

    // ---------------------------------------------------------------------
    // 4. Progress: link and start the helper
    // ---------------------------------------------------------------------

    fn build_progress(&self) -> adw::NavigationPage {
        let imp = self.imp();
        let col = column();
        col.set_valign(gtk::Align::Center);
        imp.progress_page.set_icon_name(Some("phone-symbolic"));
        col.append(&imp.progress_page);
        imp.progress_spinner.set_size_request(32, 32);
        imp.progress_spinner.set_halign(gtk::Align::Center);
        col.append(&imp.progress_spinner);
        imp.progress_retry.set_label(&gettext("Try again"));
        imp.progress_retry.add_css_class("pill");
        imp.progress_retry.add_css_class("suggested-action");
        imp.progress_retry.set_halign(gtk::Align::Center);
        let weak = self.downgrade();
        imp.progress_retry.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.set_up(true);
            }
        });
        col.append(&imp.progress_retry);
        page("progress", &gettext("Connecting"), &col)
    }

    fn set_progress(&self, title: &str, text: &str, busy: bool, retry: bool) {
        let imp = self.imp();
        imp.progress_page.set_title(title);
        imp.progress_page
            .set_description(Some(&glib::markup_escape_text(text)));
        imp.progress_spinner.set_visible(busy);
        imp.progress_spinner.set_spinning(busy);
        imp.progress_retry.set_visible(retry);
    }

    /// Follow `EnhancedState` to `ready`. `call_now`: `SetUpEnhanced()` at
    /// once (USB path, retry); otherwise only if the daemon has not linked
    /// the phone by itself shortly after pairing.
    fn set_up(&self, call_now: bool) {
        let imp = self.imp();
        let generation = imp.wait_generation.get().wrapping_add(1);
        imp.wait_generation.set(generation);
        imp.waiting.set(true);
        self.set_progress(
            &gettext("Connecting to the phone…"),
            // Translators: "Always allow" is the answer in Android's debugging
            // prompt; use Android's wording in your language.
            &gettext(
                "Keep the phone unlocked. If it asks whether to allow debugging from this computer, \
                 choose “Always allow”.",
            ),
            true,
            false,
        );

        let dialog = self.clone();
        glib::spawn_future_local(async move {
            if !call_now {
                glib::timeout_future(LINK_GRACE).await;
                let imp = dialog.imp();
                if imp.wait_generation.get() != generation || !imp.waiting.get() {
                    return;
                }
                let state = dialog.device().snapshot().enhanced_state;
                if matches!(state, EnhancedState::Starting | EnhancedState::Ready) {
                    return; // the daemon linked it by itself
                }
            }
            let backend = TetherApplication::default().backend();
            if let Err(e) = backend.set_up_enhanced(&dialog.device().id()).await {
                let imp = dialog.imp();
                if imp.wait_generation.get() != generation || !imp.waiting.get() {
                    return;
                }
                // The state may have moved on by itself meanwhile.
                if dialog.device().snapshot().enhanced_state != EnhancedState::Ready {
                    dialog.set_progress(
                        &gettext("The phone could not be connected"),
                        &e.to_string(),
                        false,
                        true,
                    );
                }
            }
        });

        let dialog = self.clone();
        glib::timeout_add_local_once(PROGRESS_TIMEOUT, move || {
            let imp = dialog.imp();
            if imp.wait_generation.get() == generation
                && imp.waiting.get()
                && imp.progress_spinner.is_spinning()
            {
                dialog.set_progress(
                    &gettext("This is taking longer than expected"),
                    &gettext(
                        "Check that the phone is unlocked, on the same network (or plugged in) and \
                         that debugging is still switched on.",
                    ),
                    false,
                    true,
                );
            }
        });
        self.state_changed();
    }

    /// The device's enhanced properties changed.
    fn state_changed(&self) {
        let imp = self.imp();
        if !imp.waiting.get() {
            return;
        }
        let d = self.device().snapshot();
        let info = TetherApplication::default()
            .daemon_info()
            .unwrap_or_default();
        match d.enhanced_state {
            EnhancedState::Ready => {
                imp.waiting.set(false);
                if EnhancedCaps::of(&d).grants {
                    imp.nav.replace_with_tags(&["grants"]);
                    self.load_grants();
                } else {
                    self.show_done();
                }
            }
            EnhancedState::Starting => self.set_progress(
                &gettext("Starting the helper on the phone…"),
                &gettext("This takes a few seconds."),
                true,
                false,
            ),
            // Not linked yet: keep waiting (the grace timer or the daemon acts).
            EnhancedState::NotSetUp => {}
            state => {
                let status = enhanced_status(&d, info.adb_state, &info.adb_version);
                debug!(state = state.as_str(), "set-up stopped");
                self.set_progress(&status.title, &status.description, false, true);
            }
        }
    }

    // ---------------------------------------------------------------------
    // 5. Grants
    // ---------------------------------------------------------------------

    fn build_grants(&self) -> adw::NavigationPage {
        let imp = self.imp();
        let col = column();
        col.append(&heading(&gettext("Permissions for the Tetheron app")));
        col.append(&body(&gettext(
            "The phone is connected. Tetheron can now switch on the permissions its phone app \
             needs, so you do not have to find each one in Android's settings. Turn on the \
             ones you want; each can be taken back in the phone's settings.",
        )));

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        imp.grants_status.set_xalign(0.0);
        imp.grants_status.set_hexpand(true);
        imp.grants_status.set_wrap(true);
        imp.grants_status.add_css_class("dim-label");
        bar.append(&imp.grants_status);
        bar.append(&imp.grants_spinner);
        imp.grants_retry.set_label(&gettext("Try again"));
        imp.grants_retry.set_visible(false);
        let weak = self.downgrade();
        imp.grants_retry.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.load_grants();
            }
        });
        bar.append(&imp.grants_retry);
        // Translators: button: allow all permissions.
        imp.grants_all.set_label(&gettext("Allow all"));
        imp.grants_all.add_css_class("suggested-action");
        let weak = self.downgrade();
        imp.grants_all.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.apply_grants(Vec::new());
            }
        });
        bar.append(&imp.grants_all);
        col.append(&bar);
        col.append(&imp.grants_group);

        let next = pill(&gettext("Continue"), false);
        let weak = self.downgrade();
        next.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.show_done();
            }
        });
        col.append(&next);
        page("grants", &gettext("Permissions"), &col)
    }

    fn set_grants_busy(&self, busy: bool) {
        let imp = self.imp();
        imp.grants_busy.set(busy);
        imp.grants_spinner.set_visible(busy);
        imp.grants_spinner.set_spinning(busy);
        imp.grants_group.set_sensitive(!busy);
        imp.grants_all
            .set_sensitive(!busy && !missing_grants(&imp.grants.borrow()).is_empty());
    }

    /// `GetGrants()`.
    fn load_grants(&self) {
        let imp = self.imp();
        imp.grants_retry.set_visible(false);
        imp.grants_status
            .set_text(&gettext("Reading the phone's permissions…"));
        self.set_grants_busy(true);
        let backend = TetherApplication::default().backend();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.get_grants(&dialog.device().id()).await;
            let imp = dialog.imp();
            match result {
                Ok(list) => {
                    *imp.grants.borrow_mut() = list;
                    dialog.rebuild_grants();
                }
                Err(e) => {
                    imp.grants_status.set_text(&gettext_f(
                        "Could not read the permissions: {error}",
                        &[("error", &e)],
                    ));
                    imp.grants_retry.set_visible(true);
                }
            }
            dialog.set_grants_busy(false);
        });
    }

    /// `ApplyGrants(items)`; empty = all.
    fn apply_grants(&self, items: Vec<String>) {
        let imp = self.imp();
        if imp.grants_busy.get() {
            return;
        }
        imp.grants_status
            .set_text(&gettext("Changing the phone's settings…"));
        self.set_grants_busy(true);
        let backend = TetherApplication::default().backend();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.apply_grants(&dialog.device().id(), &items).await;
            let imp = dialog.imp();
            match result {
                Ok(update) => merge_grants(&mut imp.grants.borrow_mut(), update),
                Err(e) => {
                    TetherApplication::default().toast(&gettext_f(
                        "Could not change the permissions: {error}",
                        &[("error", &e)],
                    ));
                }
            }
            dialog.rebuild_grants();
            dialog.set_grants_busy(false);
        });
    }

    fn rebuild_grants(&self) {
        let imp = self.imp();
        for row in imp.grants_rows.borrow_mut().drain(..) {
            imp.grants_group.remove(&row);
        }
        let grants = imp.grants.borrow().clone();
        let missing = missing_grants(&grants).len();
        imp.grants_status.set_text(&match (grants.len(), missing) {
            (0, _) => gettext("The phone reported no permissions."),
            (_, 0) => gettext("Everything is allowed."),
            (_, n) => {
                let n = n as u64;
                ngettext_f(
                    "{n} permission is not allowed yet.",
                    "{n} permissions are not allowed yet.",
                    n,
                    &[("n", &n)],
                )
            }
        });
        for g in grants {
            let (title, description) = grant_text(&g.name);
            let mut subtitle = description.to_owned();
            if !g.granted && !g.detail.trim().is_empty() {
                if !subtitle.is_empty() {
                    subtitle.push('\n');
                }
                // Translators: {reason} is the phone's reason why a permission
                // could not be switched on.
                subtitle.push_str(&gettext_f(
                    "Could not be allowed: {reason}",
                    &[("reason", &g.detail.trim())],
                ));
            }
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&title))
                .subtitle(glib::markup_escape_text(&subtitle))
                .subtitle_lines(0)
                .build();
            let switch = gtk::Switch::new();
            switch.set_valign(gtk::Align::Center);
            switch.set_active(g.granted);
            // The phone can only switch these on; taking one back is done in
            // Android's settings.
            switch.set_sensitive(!g.granted);
            if g.granted {
                switch.set_tooltip_text(Some(&gettext(
                    "Allowed. Take it back in the phone's settings.",
                )));
            }
            let weak = self.downgrade();
            let name = g.name.clone();
            switch.connect_active_notify(move |s| {
                if s.is_active() {
                    if let Some(d) = weak.upgrade() {
                        d.apply_grants(vec![name.clone()]);
                    }
                }
            });
            row.add_suffix(&switch);
            row.set_activatable_widget(Some(&switch));
            imp.grants_group.add(&row);
            imp.grants_rows.borrow_mut().push(row);
        }
    }

    // ---------------------------------------------------------------------
    // 6. Done
    // ---------------------------------------------------------------------

    fn build_done(&self) -> adw::NavigationPage {
        let imp = self.imp();
        let col = column();
        col.set_valign(gtk::Align::Center);
        let status = adw::StatusPage::builder()
            .icon_name("emblem-ok-symbolic")
            .title(gettext("The phone screen is ready"))
            .description(gettext(
                "Open it any time from the phone's page in Tetheron. Left click taps, right \
                 click goes back, the middle button goes home, and what you type goes to the \
                 phone.",
            ))
            .build();
        col.append(&status);
        imp.open_mirror.set_label(&gettext("Open phone screen"));
        imp.open_mirror.add_css_class("pill");
        imp.open_mirror.add_css_class("suggested-action");
        imp.open_mirror.set_halign(gtk::Align::Center);
        let weak = self.downgrade();
        imp.open_mirror.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                TetherApplication::default().open_mirror(&d.device(), None);
                d.close();
            }
        });
        col.append(&imp.open_mirror);
        let close = pill(&gettext("Close"), false);
        let weak = self.downgrade();
        close.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.close();
            }
        });
        col.append(&close);
        // Translators: title of the last wizard page: the set-up is finished.
        page("done", &gettext("Done"), &col)
    }

    fn show_done(&self) {
        let imp = self.imp();
        let d = self.device().snapshot();
        imp.open_mirror.set_visible(EnhancedCaps::of(&d).mirror);
        if imp.nav.visible_page().and_then(|p| p.tag()).as_deref() == Some("grants") {
            imp.nav.push_by_tag("done");
        } else {
            imp.nav.replace_with_tags(&["done"]);
        }
    }

    /// Close without asking (device or daemon went away).
    pub fn close_now(&self) {
        self.force_close();
    }
}
