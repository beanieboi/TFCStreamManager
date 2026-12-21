use futures_channel::oneshot;
use gtk4::prelude::*;
use gtk4::{
    ApplicationWindow, Box as GtkBox, Button, ButtonsType, Dialog, DialogFlags, Entry,
    FileChooserAction, FileChooserDialog, FileFilter, InputPurpose, Label, MessageDialog,
    MessageType, Orientation, ResponseType, Separator, SpinButton,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::services::backup::{self, Locations};
use crate::services::{Network, Settings, SettingsService};

pub struct SettingsDialog {
    dialog: Dialog,
    api_key_entry: Entry,
    port_entry: Entry,
    network_entry: Entry,
    refresh_spin: SpinButton,
    default_table_entry: Entry,
    /// The overlay folder as chosen in the dialog.
    overlay_dir: Rc<RefCell<PathBuf>>,
    default_overlay_dir: PathBuf,
    /// The backup folder as chosen in the dialog; creating and restoring
    /// use it before it is saved.
    backup_dir: Rc<RefCell<PathBuf>>,
    default_backup_dir: PathBuf,
    /// The port as it was, kept when the one entered is invalid.
    port: u16,
    /// Likewise.
    remote_network: String,
}

/// What the dialog sets.
pub struct DialogResult {
    pub api_key: String,
    pub port: u16,
    pub remote_network: String,
    pub refresh_interval: u32,
    pub default_table: String,
    /// `None` is the default folder.
    pub overlay_dir: Option<PathBuf>,
    /// `None` is the default folder.
    pub backup_dir: Option<PathBuf>,
}

impl SettingsDialog {
    pub fn new(
        parent: &ApplicationWindow,
        settings_service: &SettingsService,
        settings: Settings,
    ) -> Self {
        let dialog = Dialog::builder()
            .title("Einstellungen")
            .transient_for(parent)
            .modal(true)
            .default_width(500)
            .build();

        // The buttons are part of the content (see the end), so they keep
        // the same margin to the window border as everything else.
        let content = dialog.content_area();
        content.set_spacing(12);
        content.set_margin_top(20);
        content.set_margin_bottom(20);
        content.set_margin_start(20);
        content.set_margin_end(20);

        let api_key = settings_service.load_api_key().unwrap_or_default();

        // API Key
        let api_key_box = GtkBox::new(Orientation::Horizontal, 8);
        let api_key_label = Label::new(Some("API-Schlüssel:"));
        api_key_label.set_width_chars(15);
        api_key_label.set_xalign(0.0);
        let api_key_entry = Entry::builder()
            .text(&api_key)
            .visibility(false)
            .hexpand(true)
            .placeholder_text("tournament.io-API-Schlüssel")
            .build();
        api_key_box.append(&api_key_label);
        api_key_box.append(&api_key_entry);
        content.append(&api_key_box);

        // Port
        let port_box = GtkBox::new(Orientation::Horizontal, 8);
        let port_label = Label::new(Some("Webserver-Port:"));
        port_label.set_width_chars(15);
        port_label.set_xalign(0.0);
        let port_entry = Entry::builder()
            .text(settings.port.to_string())
            .input_purpose(InputPurpose::Digits)
            .max_length(5)
            .width_chars(6)
            .tooltip_text("1024–65535")
            .build();
        port_box.append(&port_label);
        port_box.append(&port_entry);
        content.append(&port_box);

        // Who may use the actions, e.g. a Stream Deck
        let network_box = GtkBox::new(Orientation::Horizontal, 8);
        let network_label = Label::new(Some("Fernsteuerung:"));
        network_label.set_width_chars(15);
        network_label.set_xalign(0.0);
        let network_entry = Entry::builder()
            .text(&settings.remote_network)
            .width_chars(18)
            .placeholder_text("nur dieser Computer")
            .tooltip_text(
                "Netz, aus dem die App ferngesteuert werden darf, z. B. 192.168.4.0/24. Leer: nur von diesem Computer.",
            )
            .build();
        network_box.append(&network_label);
        network_box.append(&network_entry);
        content.append(&network_box);

        // Refresh Interval
        let refresh_box = GtkBox::new(Orientation::Horizontal, 8);
        let refresh_label = Label::new(Some("Kickertool-Abfrage:"));
        refresh_label.set_width_chars(15);
        refresh_label.set_xalign(0.0);
        let refresh_spin = SpinButton::with_range(1.0, 300.0, 1.0);
        refresh_spin.set_value(settings.refresh_interval as f64);
        let refresh_suffix = Label::new(Some("Sekunden"));
        refresh_box.append(&refresh_label);
        refresh_box.append(&refresh_spin);
        refresh_box.append(&refresh_suffix);
        content.append(&refresh_box);

        // Saves choosing the table after the tournament
        let default_table_box = GtkBox::new(Orientation::Horizontal, 8);
        let default_table_label = Label::new(Some("Standard-Tisch:"));
        default_table_label.set_width_chars(15);
        default_table_label.set_xalign(0.0);
        let default_table_entry = Entry::builder()
            .text(&settings.default_table)
            .width_chars(18)
            .placeholder_text("keiner")
            .tooltip_text(
                "Nummer oder Name des Kickertool-Tischs, z. B. 1. Wird beim Wählen eines Turniers ausgewählt, wenn das Turnier ihn hat.",
            )
            .build();
        default_table_box.append(&default_table_label);
        default_table_box.append(&default_table_entry);
        content.append(&default_table_box);

        // All overlay templates come from this folder; the match on the
        // table decides which one is on air.
        let overlay_dir = Rc::new(RefCell::new(settings_service.overlay_dir(&settings)));
        folder_rows(
            &content,
            &dialog,
            "Overlay-Ordner:",
            "Overlay-Ordner wählen",
            Rc::clone(&overlay_dir),
        );

        content.append(&Separator::new(Orientation::Horizontal));
        let backup_dir = Rc::new(RefCell::new(settings_service.backup_dir(&settings)));
        folder_rows(
            &content,
            &dialog,
            "Sicherungen:",
            "Sicherungs-Ordner wählen",
            Rc::clone(&backup_dir),
        );
        Self::backup_section(
            &content,
            &dialog,
            parent,
            settings_service.backup_locations(&settings),
            Rc::clone(&backup_dir),
        );

        let buttons = GtkBox::new(Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        buttons.set_margin_top(12);
        for (label, response) in [
            ("Abbrechen", ResponseType::Cancel),
            ("Speichern", ResponseType::Accept),
        ] {
            let button = Button::with_label(label);
            if response == ResponseType::Accept {
                button.add_css_class("suggested-action");
            }
            let dialog = dialog.clone();
            button.connect_clicked(move |_| dialog.response(response));
            buttons.append(&button);
        }
        content.append(&buttons);

        Self {
            dialog,
            api_key_entry,
            port_entry,
            network_entry,
            refresh_spin,
            default_table_entry,
            overlay_dir,
            default_overlay_dir: settings_service.default_overlay_dir(),
            backup_dir,
            default_backup_dir: settings_service.default_backup_dir(),
            port: settings.port,
            remote_network: settings.remote_network,
        }
    }

    /// "Sicherung": back up the app and OBS, or restore a backup (applied
    /// at the next start, see `services::backup`).
    fn backup_section(
        content: &GtkBox,
        dialog: &Dialog,
        parent: &ApplicationWindow,
        locations: Locations,
        backup_dir: Rc<RefCell<PathBuf>>,
    ) {
        let row = GtkBox::new(Orientation::Horizontal, 8);
        let label = Label::new(Some("Sicherung:"));
        label.set_width_chars(15);
        label.set_xalign(0.0);
        label.set_valign(gtk4::Align::Start);
        let what = Label::builder()
            .label("Einstellungen, Spiel, Spielprotokoll, Overlays und OBS (ohne Schlüssel).")
            .hexpand(true)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .selectable(true)
            .build();
        row.append(&label);
        row.append(&what);
        content.append(&row);

        let buttons = GtkBox::new(Orientation::Horizontal, 8);
        let indent = Label::new(None);
        indent.set_width_chars(15);
        let create_button = Button::with_label("Sicherung erstellen");
        let restore_button = Button::with_label("Wiederherstellen…");
        buttons.append(&indent);
        buttons.append(&create_button);
        buttons.append(&restore_button);
        content.append(&buttons);

        let status = Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .selectable(true)
            .margin_start(8 + 15 * 8)
            .visible(false)
            .build();
        content.append(&status);
        let show = {
            let status = status.clone();
            move |text: &str| {
                status.set_label(text);
                status.set_visible(true);
            }
        };

        let config_dir = locations.config_dir.clone();
        {
            let (show, backup_dir) = (show.clone(), Rc::clone(&backup_dir));
            create_button.connect_clicked(move |button| {
                button.set_sensitive(false);
                show("Sicherung läuft…");
                let (loc, dir) = (locations.clone(), backup_dir.borrow().clone());
                let rx = in_background(move || backup::create(&loc, &dir, ""));
                let (button, show) = (button.clone(), show.clone());
                glib::spawn_future_local(async move {
                    show(&match rx.await {
                        Ok(Ok(report)) => report.summary(),
                        Ok(Err(e)) => format!("Sicherung fehlgeschlagen: {e:#}"),
                        Err(_) => "Sicherung abgebrochen".to_owned(),
                    });
                    button.set_sensitive(true);
                });
            });
        }
        let (dialog, parent) = (dialog.clone(), parent.clone());
        restore_button.connect_clicked(move |_| {
            let (dialog2, parent, show) = (dialog.clone(), parent.clone(), show.clone());
            let config_dir = config_dir.clone();
            choose_backup(&dialog, &backup_dir.borrow(), move |archive| {
                confirm_restore(&dialog2, &parent, archive, config_dir.clone(), show.clone())
            });
        });
    }

    pub fn run<F>(&self, callback: F)
    where
        F: Fn(Option<DialogResult>) + 'static,
    {
        let api_key_entry = self.api_key_entry.clone();
        let port_entry = self.port_entry.clone();
        let refresh_spin = self.refresh_spin.clone();
        let default_table_entry = self.default_table_entry.clone();
        let overlay_dir = Rc::clone(&self.overlay_dir);
        let default_overlay_dir = self.default_overlay_dir.clone();
        let backup_dir = Rc::clone(&self.backup_dir);
        let default_backup_dir = self.default_backup_dir.clone();
        let current_port = self.port;
        let network_entry = self.network_entry.clone();
        let current_network = self.remote_network.clone();

        self.dialog.connect_response(move |dialog, response| {
            let result = if response == ResponseType::Accept {
                // An invalid port keeps the current one.
                let port = port_entry
                    .text()
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p >= 1024)
                    .unwrap_or(current_port);
                // So does an invalid network; empty is valid.
                let network = network_entry.text().trim().to_owned();
                let remote_network = if network.is_empty() || network.parse::<Network>().is_ok() {
                    network
                } else {
                    current_network.clone()
                };
                let dir = overlay_dir.borrow().clone();
                Some(DialogResult {
                    api_key: api_key_entry.text().to_string(),
                    port,
                    remote_network,
                    refresh_interval: refresh_spin.value() as u32,
                    default_table: default_table_entry.text().trim().to_owned(),
                    overlay_dir: (dir != default_overlay_dir).then_some(dir),
                    backup_dir: Some(backup_dir.borrow().clone())
                        .filter(|d| *d != default_backup_dir),
                })
            } else {
                None
            };

            dialog.close();
            callback(result);
        });

        self.dialog.present();
    }
}

/// A folder setting: the label, the full path on its own line, and below it
/// "Wählen…" and "Ordner öffnen". `dir` holds the folder as chosen.
fn folder_rows(
    content: &GtkBox,
    dialog: &Dialog,
    label: &str,
    chooser_title: &str,
    dir: Rc<RefCell<PathBuf>>,
) {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    let label = Label::new(Some(label));
    label.set_width_chars(15);
    label.set_xalign(0.0);
    label.set_valign(gtk4::Align::Start);
    let path_label = Label::builder()
        .label(dir.borrow().to_string_lossy().as_ref())
        .hexpand(true)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .selectable(true)
        .build();
    row.append(&label);
    row.append(&path_label);
    content.append(&row);

    let buttons = GtkBox::new(Orientation::Horizontal, 8);
    let indent = Label::new(None);
    indent.set_width_chars(15);
    let choose_button = Button::with_label("Wählen…");
    let open_button = Button::with_label("Ordner öffnen");
    buttons.append(&indent);
    buttons.append(&choose_button);
    buttons.append(&open_button);
    content.append(&buttons);

    let (dialog_clone, chosen, title) = (dialog.clone(), Rc::clone(&dir), chooser_title.to_owned());
    choose_button.connect_clicked(move |_| {
        let chooser = FileChooserDialog::new(
            Some(title.as_str()),
            Some(&dialog_clone),
            FileChooserAction::SelectFolder,
            &[
                ("Abbrechen", ResponseType::Cancel),
                ("Wählen", ResponseType::Accept),
            ],
        );
        let current = chosen.borrow().clone();
        if current.is_dir() {
            let _ = chooser.set_current_folder(Some(&gtk4::gio::File::for_path(&current)));
        }
        let chosen = Rc::clone(&chosen);
        let label = path_label.clone();
        chooser.connect_response(move |chooser, response| {
            if response == ResponseType::Accept
                && let Some(path) = chooser.file().and_then(|f| f.path())
            {
                label.set_label(path.to_string_lossy().as_ref());
                *chosen.borrow_mut() = path;
            }
            chooser.close();
        });
        chooser.present();
    });

    let dialog = dialog.clone();
    open_button.connect_clicked(move |_| {
        let dir = dir.borrow().clone();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            tracing::warn!("Cannot create {}: {e}", dir.display());
            return;
        }
        let uri = gtk4::gio::File::for_path(&dir).uri();
        gtk4::show_uri(Some(&dialog), &uri, 0);
    });
}

/// Runs `work` on a thread of its own; the result arrives on the GTK loop.
fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> oneshot::Receiver<T> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx
}

fn choose_backup(parent: &Dialog, dir: &Path, chosen: impl Fn(PathBuf) + 'static) {
    let chooser = FileChooserDialog::new(
        Some("Sicherung wählen"),
        Some(parent),
        FileChooserAction::Open,
        &[
            ("Abbrechen", ResponseType::Cancel),
            ("Wählen", ResponseType::Accept),
        ],
    );
    let filter = FileFilter::new();
    filter.set_name(Some("TFC-Sicherungen"));
    filter.add_pattern("*.tar.gz");
    chooser.add_filter(&filter);
    if dir.is_dir() {
        let _ = chooser.set_current_folder(Some(&gtk4::gio::File::for_path(dir)));
    }
    chooser.connect_response(move |chooser, response| {
        let file = chooser.file().and_then(|f| f.path());
        chooser.close();
        if response == ResponseType::Accept
            && let Some(path) = file
        {
            chosen(path);
        }
    });
    chooser.present();
}

/// Asks, unpacks the backup for the next start, and restarts the app.
fn confirm_restore(
    dialog: &Dialog,
    parent: &ApplicationWindow,
    archive: PathBuf,
    config_dir: PathBuf,
    show: impl Fn(&str) + Clone + 'static,
) {
    if backup::obs_running() {
        show("OBS läuft: bitte OBS beenden und erneut versuchen.");
        return;
    }
    let question = MessageDialog::new(
        Some(dialog),
        DialogFlags::MODAL,
        MessageType::Question,
        ButtonsType::OkCancel,
        "Sicherung wiederherstellen?",
    );
    question.format_secondary_text(Some(&format!(
        "{}\n\nDie App startet neu und ersetzt Einstellungen, Spiel, Overlays und \
         OBS-Szenen durch die der Sicherung. Der jetzige Stand wird vorher gesichert. \
         API- und Streamschlüssel bleiben, wie sie sind.",
        archive.file_name().unwrap_or_default().to_string_lossy()
    )));
    let (dialog, parent) = (dialog.clone(), parent.clone());
    question.connect_response(move |question, response| {
        question.close();
        if response != ResponseType::Ok {
            return;
        }
        show("Sicherung wird gelesen…");
        let (archive, config_dir) = (archive.clone(), config_dir.clone());
        let rx = in_background(move || backup::stage(&archive, &config_dir));
        let (dialog, parent, show) = (dialog.clone(), parent.clone(), show.clone());
        glib::spawn_future_local(async move {
            match rx.await {
                Ok(Ok(_)) => {
                    backup::request_restart();
                    dialog.close();
                    // Stops the server like any close, then quits; main
                    // starts the app again.
                    parent.close();
                }
                Ok(Err(e)) => show(&format!("Nicht wiederhergestellt: {e:#}")),
                Err(_) => show("Wiederherstellung abgebrochen"),
            }
        });
    });
    question.present();
}

/// After a restore at startup: what was done, or why not.
pub fn show_restore_report(parent: &ApplicationWindow, ok: bool, text: &str) {
    let (kind, heading) = if ok {
        (MessageType::Info, "Sicherung wiederhergestellt")
    } else {
        (MessageType::Error, "Sicherung nicht wiederhergestellt")
    };
    let dialog = MessageDialog::new(
        Some(parent),
        DialogFlags::MODAL,
        kind,
        ButtonsType::Ok,
        heading,
    );
    dialog.format_secondary_text(Some(text));
    dialog.connect_response(|dialog, _| dialog.close());
    dialog.present();
}
