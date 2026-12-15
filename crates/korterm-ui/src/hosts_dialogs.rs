//! Dialogs of the SSH host panel: one for a host, one for a group.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use korterm_ssh::meta::{
    auto_color, parse_color, IdentityPassphrase, IdentityPassphraseWhere, PasswordWhere,
};
use korterm_ssh::store::{self, Paths};
use korterm_ssh::{Error, Host};
use zeroize::Zeroizing;

use crate::i18n::{is_russian, text};
use crate::passwords::{self, Availability};
use crate::prefs::{grid, row};

/// What the host dialog needs.
pub struct HostForm {
    pub parent: gtk4::Window,
    pub paths: Paths,
    /// Name of the host being edited; none for a new one.
    pub editing: Option<String>,
    /// What the fields start with.
    pub initial: Host,
    /// False for a host that shares its `Host` line with others.
    pub editable: bool,
    /// Existing groups, to pick from.
    pub groups: Vec<String>,
    /// Where the host's password is kept, if it has one saved.
    pub password: Option<PasswordWhere>,
    /// Keyring passphrase binding for the host's exact identity file.
    pub identity_passphrase: Option<IdentityPassphrase>,
    /// Called after the host was saved.
    pub done: Rc<dyn Fn()>,
}

/// What the group dialog needs.
pub struct GroupForm {
    pub parent: gtk4::Window,
    pub paths: Paths,
    /// The group being edited, its own colour (if it has one) and the colour it is drawn with;
    /// none for a new group.
    pub existing: Option<(String, Option<String>, String)>,
    /// Called after the group was saved.
    pub done: Rc<dyn Fn()>,
}

/// A modal window that Escape closes.
pub(crate) fn dialog(parent: &gtk4::Window, title: &str, width: i32) -> gtk4::Window {
    dialog_with_resizable(parent, title, width, false)
}

/// A modal window with configurable resizability that Escape closes.
pub(crate) fn dialog_with_resizable(
    parent: &gtk4::Window,
    title: &str,
    width: i32,
    resizable: bool,
) -> gtk4::Window {
    dialog_with_options(parent, title, width, resizable, true)
}

/// A transient dialog window with configurable resizability and modality that Escape closes.
pub(crate) fn dialog_with_options(
    parent: &gtk4::Window,
    title: &str,
    width: i32,
    resizable: bool,
    modal: bool,
) -> gtk4::Window {
    let window = gtk4::Window::builder()
        .title(title)
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(modal)
        .resizable(resizable)
        .default_width(width)
        .build();
    let keys = gtk4::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    crate::modal::style_window(&window, resizable);
    window
}

pub(crate) fn field(text: &str, placeholder: &str) -> gtk4::Entry {
    let entry = gtk4::Entry::new();
    entry.set_text(text);
    entry.set_placeholder_text(Some(placeholder));
    entry.set_hexpand(true);
    entry.set_activates_default(true);
    entry
}

fn non_empty(entry: &gtk4::Entry) -> Option<String> {
    let text = entry.text().trim().to_string();
    (!text.is_empty()).then_some(text)
}

async fn restore_identity_item(
    host: &str,
    binding: &IdentityPassphrase,
    previous: Option<&Zeroizing<String>>,
) -> Result<(), String> {
    match previous {
        Some(secret) => {
            passwords::store_identity_secret(host, &binding.identity_file, secret).await
        }
        None => passwords::remove_identity_secret(host, &binding.identity_file).await,
    }
}

async fn rollback_moved_password(
    paths: &Paths,
    old: Option<&str>,
    new: &str,
    kept: Option<PasswordWhere>,
    replaced: bool,
) -> Result<(), String> {
    match (old, kept, replaced) {
        (_, kept, true) => passwords::forget(paths, new, kept).await,
        (Some(old), Some(kept), false) => {
            passwords::rename(paths, new, old, kept).await.map(|_| ())
        }
        _ => Ok(()),
    }
}

fn localized_error(english: &str, russian: &str, error: impl std::fmt::Display) -> String {
    format!("{}: {error}", text(english, russian))
}

fn rollback_failure(english: &str, russian: &str, error: &str) -> String {
    localized_error(english, russian, error)
}

fn rollback_suffix(failures: &[String]) -> String {
    if failures.is_empty() {
        String::new()
    } else if is_russian() {
        format!(" Проблемы при откате: {}.", failures.join("; "))
    } else {
        format!(" Rollback problems: {}.", failures.join("; "))
    }
}

/// The button row and the error line under a form; returns the Save button and the error label.
pub(crate) fn footer(window: &gtk4::Window, form: &gtk4::Box) -> (gtk4::Button, gtk4::Label) {
    let error = gtk4::Label::new(None);
    error.set_xalign(0.0);
    error.set_wrap(true);
    error.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    error.set_width_chars(1);
    error.set_max_width_chars(60);
    error.add_css_class("error");
    error.set_margin_start(12);
    error.set_margin_end(12);
    error.set_visible(false);
    error.connect_label_notify(|label| label.set_visible(!label.label().is_empty()));
    form.append(&error);

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.add_css_class("korterm-modal-actions");
    buttons.set_halign(gtk4::Align::End);
    buttons.set_margin_top(12);
    buttons.set_margin_bottom(12);
    buttons.set_margin_start(12);
    buttons.set_margin_end(12);
    let cancel = gtk4::Button::with_label(text("Cancel", "Отмена"));
    cancel.add_css_class("korterm-modal-cancel");
    {
        let weak = window.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        });
    }
    let save = gtk4::Button::with_label(text("Save", "Сохранить"));
    save.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&save);
    form.append(&buttons);
    window.set_default_widget(Some(&save));
    (save, error)
}

/// The fields of the host dialog and what saving it needs, shared by the handlers.
struct HostState {
    window: glib::WeakRef<gtk4::Window>,
    paths: Paths,
    /// The name the host has now: none until a new host is saved, then the saved name.
    editing: RefCell<Option<String>>,
    /// Where its password is kept, if one is.
    kept: Cell<Option<PasswordWhere>>,
    identity_passphrase_kept: RefCell<Option<IdentityPassphrase>>,
    done: Rc<dyn Fn()>,
    name: gtk4::Entry,
    group: gtk4::Entry,
    address: gtk4::Entry,
    user: gtk4::Entry,
    port: gtk4::Entry,
    identity: gtk4::Entry,
    identity_passphrase: gtk4::PasswordEntry,
    identity_passphrase_status: gtk4::Label,
    forget_identity_passphrase: gtk4::Button,
    jump: gtk4::Entry,
    password: gtk4::PasswordEntry,
    password_status: gtk4::Label,
    forget: gtk4::Button,
    error: gtk4::Label,
    save: gtk4::Button,
}

impl HostState {
    /// The host the fields describe; none, with the reason shown, when a field cannot be read.
    fn read_host(&self) -> Option<Host> {
        let port = match non_empty(&self.port) {
            None => None,
            Some(value) => match value.parse::<u16>() {
                Ok(port) if port != 0 => Some(port),
                _ => {
                    self.error.set_label(text(
                        "The port must be a number from 1 to 65535.",
                        "Порт должен быть числом от 1 до 65535.",
                    ));
                    return None;
                }
            },
        };
        let identity_file = non_empty(&self.identity).map(|text| match text.strip_prefix("~/") {
            Some(rest) => self.paths.home.join(rest),
            None => PathBuf::from(text),
        });
        Some(Host {
            name: self.name.text().trim().to_string(),
            group: non_empty(&self.group),
            host: self.address.text().trim().to_string(),
            user: non_empty(&self.user),
            port,
            identity_file,
            jump: non_empty(&self.jump),
        })
    }

    /// Shows where the password is kept, and whether there is one to forget.
    fn show_password_status(&self) {
        let kept = self.kept.get();
        self.password_status.set_label(match kept {
            Some(PasswordWhere::Keyring) => text(
                "A password is saved in the system keyring.",
                "Пароль сохранён в системном хранилище ключей.",
            ),
            None => text("No password is saved.", "Сохранённого пароля нет."),
        });
        self.forget.set_visible(kept.is_some());
        self.password.set_placeholder_text(Some(if kept.is_some() {
            text(
                "leave empty to keep the saved one",
                "оставьте пустым, чтобы сохранить текущий",
            )
        } else {
            text("optional", "необязательно")
        }));
    }

    fn show_identity_passphrase_status(&self) {
        let binding = self.identity_passphrase_kept.borrow();
        match binding.as_ref() {
            Some(binding) => self.identity_passphrase_status.set_label(&if is_russian() {
                format!(
                    "Ключевая фраза сохранена в системном хранилище ключей для {}.",
                    binding.identity_file.display()
                )
            } else {
                format!(
                    "A key passphrase is saved in the system keyring for {}.",
                    binding.identity_file.display()
                )
            }),
            None => self.identity_passphrase_status.set_label(text(
                "No key passphrase is saved.",
                "Ключевая фраза не сохранена.",
            )),
        }
        self.forget_identity_passphrase
            .set_visible(binding.is_some());
        self.identity_passphrase
            .set_placeholder_text(Some(if binding.is_some() {
                text(
                    "leave empty to keep the saved one",
                    "оставьте пустым, чтобы сохранить текущую",
                )
            } else {
                text("optional", "необязательно")
            }));
        self.identity_passphrase
            .set_sensitive(!self.identity.text().trim().is_empty());
    }

    /// Saves the host and its password. A saved password follows a rename first, so that a
    /// failure leaves the host as it was; a new or changed password is saved after the host, so
    /// that a keyring that is refused or dismissed leaves the host as the user made it, and the
    /// dialog says so. Whatever fails after something else was done puts that back.
    async fn save_all(&self, host: Host) -> Result<(), String> {
        // Validate and reject a duplicate alias before touching Secret Service: a bad form must
        // never replace a working credential item belonging to another host.
        host.validate().map_err(|err| {
            format!(
                "{}: {err}",
                text("The host data is invalid", "Данные узла некорректны")
            )
        })?;
        let editing = self.editing.borrow().clone();
        if editing.as_deref() != Some(host.name.as_str())
            && store::Inventory::load(&self.paths)
                .map_err(|err| {
                    format!(
                        "{}: {err}",
                        text(
                            "The existing hosts could not be checked",
                            "Не удалось проверить существующие узлы"
                        )
                    )
                })?
                .find(&host.name)
                .is_some()
        {
            return Err(if is_russian() {
                format!("Узел '{}' уже существует.", host.name)
            } else {
                format!("Host '{}' already exists.", host.name)
            });
        }
        let secret: Option<Zeroizing<String>> = {
            let text = self.password.text();
            (!text.is_empty()).then(|| Zeroizing::new(text.to_string()))
        };
        let identity_secret: Option<Zeroizing<String>> = {
            let text = self.identity_passphrase.text();
            (!text.is_empty()).then(|| Zeroizing::new(text.to_string()))
        };
        if secret.is_some() {
            match passwords::keyring_availability().await {
                Availability::Yes => {}
                Availability::No(why) => {
                    return Err(if is_russian() {
                        format!("Хранилище ключей недоступно, поэтому пароль не сохранён и узел не изменён: {why}")
                    } else {
                        format!("The keyring is unavailable, so the password was not saved and the host was not changed: {why}")
                    });
                }
                // A keyring that exists but refused (unlocking was dismissed, or it timed out)
                // is not "no keyring": saving is not offered for it.
                Availability::Failed(why) => {
                    return Err(if is_russian() {
                        format!(
                            "Хранилище ключей недоступно, поэтому пароль не сохранён и узел не \
                             изменён: {why}"
                        )
                    } else {
                        format!(
                            "The keyring could not be used, so the password was not saved, and \
                             the host was not changed: {why}"
                        )
                    });
                }
            }
        }
        let old = editing;
        let renamed = old.as_deref().filter(|old| *old != host.name);
        let was = self.kept.get();
        let mut kept = was;
        let mut problem: Option<String> = None;

        let old_identity = self.identity_passphrase_kept.borrow().clone();
        let new_identity = host
            .identity_file
            .as_deref()
            .and_then(passwords::normalize_identity_path);
        if identity_secret.is_some() && new_identity.is_none() {
            return Err(text(
                "Choose an absolute identity file before saving its passphrase.",
                "Перед сохранением ключевой фразы выберите файл ключа по абсолютному пути.",
            )
            .into());
        }
        let mut desired_identity = match (&identity_secret, &new_identity, &old_identity) {
            (Some(_), Some(path), _) => Some(IdentityPassphrase {
                identity_file: path.clone(),
                kept: IdentityPassphraseWhere::Keyring,
            }),
            (None, Some(path), Some(binding)) if binding.identity_file == *path => {
                Some(binding.clone())
            }
            _ => None,
        };
        let mut staged_identity = false;
        let mut staged_previous: Option<Zeroizing<String>> = None;
        if let (true, Some(binding)) = (
            identity_secret.is_some() || renamed.is_some(),
            desired_identity.as_ref(),
        ) {
            staged_previous = passwords::lookup_identity_passphrase(&host.name, binding)
                .await
                .map_err(|err| {
                    localized_error(
                        "The existing key passphrase could not be read",
                        "Не удалось прочитать сохранённую ключевую фразу",
                        err,
                    )
                })?;
        }
        if let (Some(secret), Some(binding)) = (&identity_secret, &desired_identity) {
            passwords::store_identity_secret(&host.name, &binding.identity_file, secret)
                .await
                .map_err(|err| {
                    localized_error(
                        "The key passphrase could not be saved",
                        "Не удалось сохранить ключевую фразу",
                        err,
                    )
                })?;
            staged_identity = true;
        } else if renamed.is_some() {
            if let (Some(old_name), Some(binding)) = (old.as_deref(), desired_identity.as_ref()) {
                if let Some(saved) = passwords::lookup_identity_passphrase(
                    old_name,
                    old_identity
                        .as_ref()
                        .expect("desired binding came from old binding"),
                )
                .await
                .map_err(|err| {
                    localized_error(
                        "The existing key passphrase could not be read",
                        "Не удалось прочитать сохранённую ключевую фразу",
                        err,
                    )
                })? {
                    passwords::store_identity_secret(&host.name, &binding.identity_file, &saved)
                        .await
                        .map_err(|err| {
                            localized_error(
                                "The key passphrase could not be moved to the new name",
                                "Не удалось перенести ключевую фразу под новое имя",
                                err,
                            )
                        })?;
                    staged_identity = true;
                } else {
                    desired_identity = None;
                }
            }
        }

        // 1. A password that is saved goes with the host to its new name.
        let mut moved_early = false;
        if let (Some(old), Some(was)) = (renamed, was) {
            let step = match &secret {
                Some(secret) => {
                    passwords::save(&self.paths, &host.name, secret)
                        .await
                        .map(|saved| {
                            problem = saved.warning.map(|warning| {
                                localized_error(
                                    "Password warning",
                                    "Предупреждение о пароле",
                                    warning,
                                )
                            });
                            saved.kept
                        })
                }
                None => passwords::rename(&self.paths, old, &host.name, was).await,
            };
            match step {
                Ok(now) => {
                    kept = Some(now);
                    moved_early = true;
                }
                Err(err) => {
                    let rollback = if staged_identity {
                        match &desired_identity {
                            Some(binding) => {
                                restore_identity_item(&host.name, binding, staged_previous.as_ref())
                                    .await
                                    .err()
                            }
                            None => None,
                        }
                    } else {
                        None
                    };
                    let mut message = if is_russian() {
                        format!(
                            "Не удалось перенести пароль под новое имя, поэтому узел не \
                             переименован: {err}"
                        )
                    } else {
                        format!(
                            "The password could not be moved to the new name, so the host was not \
                             renamed: {err}"
                        )
                    };
                    if let Some(rollback) = rollback {
                        message.push_str(&if is_russian() {
                            format!(
                                " Также не удалось откатить подготовленную ключевую фразу: \
                                 {rollback}"
                            )
                        } else {
                            format!(
                                " The staged key passphrase also could not be rolled back: \
                                 {rollback}"
                            )
                        });
                    }
                    return Err(message);
                }
            }
        }

        // 2. Remove an obsolete old selector before committing metadata. If anything after this
        // fails, its secret is restored, so no unreachable keyring item is left behind.
        let old_identity_changes = match (old.as_deref(), old_identity.as_ref()) {
            (Some(old_name), Some(old_binding)) => {
                old_name != host.name
                    || desired_identity
                        .as_ref()
                        .is_none_or(|binding| binding.identity_file != old_binding.identity_file)
            }
            _ => false,
        };
        let mut removed_old_identity: Option<Zeroizing<String>> = None;
        if old_identity_changes {
            let old_name = old.as_deref().expect("an old binding has an old host");
            let old_binding = old_identity.as_ref().expect("checked above");
            removed_old_identity =
                match passwords::lookup_identity_passphrase(old_name, old_binding).await {
                    Ok(secret) => secret,
                    Err(err) => {
                        let mut failures = Vec::new();
                        if moved_early {
                            if let Err(rollback) = rollback_moved_password(
                                &self.paths,
                                old.as_deref(),
                                &host.name,
                                kept,
                                secret.is_some(),
                            )
                            .await
                            {
                                failures.push(rollback_failure(
                                    "password rollback failed",
                                    "не удалось откатить пароль",
                                    &rollback,
                                ));
                            }
                        }
                        if staged_identity {
                            if let Some(binding) = &desired_identity {
                                if let Err(rollback) = restore_identity_item(
                                    &host.name,
                                    binding,
                                    staged_previous.as_ref(),
                                )
                                .await
                                {
                                    failures.push(rollback_failure(
                                        "staged passphrase rollback failed",
                                        "не удалось откатить подготовленную ключевую фразу",
                                        &rollback,
                                    ));
                                }
                            }
                        }
                        let suffix = rollback_suffix(&failures);
                        return Err(if is_russian() {
                            format!(
                                "Не удалось прочитать прежнюю ключевую фразу, поэтому узел не \
                             изменён: {err}.{suffix}"
                            )
                        } else {
                            format!(
                                "The old key passphrase could not be read, so the host was not \
                             changed: {err}.{suffix}"
                            )
                        });
                    }
                };
            if let Err(err) =
                passwords::remove_identity_secret(old_name, &old_binding.identity_file).await
            {
                let mut failures = Vec::new();
                if moved_early {
                    if let Err(rollback) = rollback_moved_password(
                        &self.paths,
                        old.as_deref(),
                        &host.name,
                        kept,
                        secret.is_some(),
                    )
                    .await
                    {
                        failures.push(rollback_failure(
                            "password rollback failed",
                            "не удалось откатить пароль",
                            &rollback,
                        ));
                    }
                }
                if staged_identity {
                    if let Some(binding) = &desired_identity {
                        if let Err(rollback) =
                            restore_identity_item(&host.name, binding, staged_previous.as_ref())
                                .await
                        {
                            failures.push(rollback_failure(
                                "staged passphrase rollback failed",
                                "не удалось откатить подготовленную ключевую фразу",
                                &rollback,
                            ));
                        }
                    }
                }
                let suffix = rollback_suffix(&failures);
                return Err(if is_russian() {
                    format!(
                        "Не удалось удалить прежнюю ключевую фразу, поэтому узел не изменён: \
                         {err}.{suffix}"
                    )
                } else {
                    format!(
                        "The old key passphrase could not be deleted, so the host was not \
                         changed: {err}.{suffix}"
                    )
                });
            }
        }

        // 3. The host and the non-secret identity binding share one file transaction.
        let binding_for_meta = desired_identity.clone();
        let host_name_for_meta = host.name.clone();
        if let Err(err) =
            store::save_host_with_meta(&self.paths, old.as_deref(), &host, move |meta| {
                meta.set_identity_passphrase(&host_name_for_meta, binding_for_meta);
                Ok(())
            })
        {
            let mut failures = Vec::new();
            if moved_early {
                if let Err(rollback) = rollback_moved_password(
                    &self.paths,
                    old.as_deref(),
                    &host.name,
                    kept,
                    secret.is_some(),
                )
                .await
                {
                    failures.push(rollback_failure(
                        "password rollback failed",
                        "не удалось откатить пароль",
                        &rollback,
                    ));
                }
            }
            if staged_identity {
                if let Some(binding) = &desired_identity {
                    if let Err(rollback) =
                        restore_identity_item(&host.name, binding, staged_previous.as_ref()).await
                    {
                        failures.push(rollback_failure(
                            "staged passphrase rollback failed",
                            "не удалось откатить подготовленную ключевую фразу",
                            &rollback,
                        ));
                    }
                }
            }
            if old_identity_changes {
                if let (Some(old_name), Some(old_binding), Some(previous)) = (
                    old.as_deref(),
                    old_identity.as_ref(),
                    removed_old_identity.as_ref(),
                ) {
                    if let Err(rollback) = passwords::store_identity_secret(
                        old_name,
                        &old_binding.identity_file,
                        previous,
                    )
                    .await
                    {
                        failures.push(rollback_failure(
                            "old passphrase restore failed",
                            "не удалось восстановить прежнюю ключевую фразу",
                            &rollback,
                        ));
                    }
                }
            }
            let suffix = rollback_suffix(&failures);
            return Err(if is_russian() {
                format!("Не удалось сохранить узел: {err}.{suffix}")
            } else {
                format!("The host could not be saved: {err}.{suffix}")
            });
        }
        *self.editing.borrow_mut() = Some(host.name.clone());
        *self.identity_passphrase_kept.borrow_mut() = desired_identity;
        self.identity_passphrase.set_text("");
        self.show_identity_passphrase_status();

        // 3. The password, if it was not saved already; the old name's copy goes.
        if let Some(secret) = &secret {
            if !moved_early {
                match passwords::save(&self.paths, &host.name, secret).await {
                    Ok(saved) => {
                        kept = Some(saved.kept);
                        problem = saved.warning.map(|warning| {
                            localized_error("Password warning", "Предупреждение о пароле", warning)
                        });
                    }
                    Err(err) => {
                        problem = Some(if is_russian() {
                            format!("Узел сохранён, но его пароль не сохранён: {err}")
                        } else {
                            format!("The host was saved, but not its password: {err}")
                        });
                    }
                }
            } else if let (Some(old), Some(was)) = (renamed, was) {
                if let Err(err) = passwords::forget(&self.paths, old, Some(was)).await {
                    problem = Some(if is_russian() {
                        format!(
                            "Узел и его пароль сохранены, но не удалось удалить копию пароля под \
                             прежним именем {old}: {err}"
                        )
                    } else {
                        format!(
                            "The host and its password were saved, but the copy under the old \
                             name {old} could not be deleted: {err}"
                        )
                    });
                }
            }
        }
        self.kept.set(kept);
        // What was typed stays when the password was not saved, so that a retry does not need it
        // typed again.
        if problem.is_none() || secret.is_none() {
            self.password.set_text("");
        }
        self.show_password_status();
        (self.done)();
        problem.map_or(Ok(()), Err)
    }
}

async fn save_flow(state: Rc<HostState>) {
    state.error.set_label("");
    let Some(host) = state.read_host() else {
        return;
    };
    // Neither button works while this is going on: Forget would race the save.
    state.save.set_sensitive(false);
    state.forget.set_sensitive(false);
    state.forget_identity_passphrase.set_sensitive(false);
    let outcome = state.save_all(host).await;
    state.forget.set_sensitive(true);
    state.forget_identity_passphrase.set_sensitive(true);
    match outcome {
        Ok(()) => {
            if let Some(window) = state.window.upgrade() {
                window.close();
            }
        }
        Err(message) => {
            state.error.set_label(&message);
            state.save.set_sensitive(true);
        }
    }
}

fn host_row(grid: &gtk4::Grid, line: i32, label: &str, field: &impl IsA<gtk4::Widget>) {
    let caption = gtk4::Label::new(Some(label));
    caption.set_xalign(0.0);
    caption.set_hexpand(false);
    grid.attach(&caption, 0, line, 1, 1);
    grid.attach(field, 1, line, 1, 1);
}

fn host_dialog_bounds(parent: &gtk4::Window) -> (i32, i32) {
    let monitor = parent
        .surface()
        .and_then(|surface| gdk::Display::default().and_then(|d| d.monitor_at_surface(&surface)))
        .or_else(|| {
            gdk::Display::default()
                .and_then(|display| display.monitors().item(0))
                .and_downcast::<gdk::Monitor>()
        });
    let (screen_w, screen_h) = monitor
        .map(|m| {
            let g = m.geometry();
            (g.width(), g.height())
        })
        .unwrap_or_else(|| (parent.width().max(640), parent.height().max(480)));
    (
        (screen_w - 64).clamp(320, 520),
        (screen_h - 160).clamp(240, 680),
    )
}

pub fn host_dialog(form: HostForm) {
    let _ = build_host_dialog(form);
}

fn build_host_dialog(form: HostForm) -> gtk4::Window {
    let HostForm {
        parent,
        paths,
        editing,
        initial,
        editable,
        groups,
        password: kept,
        identity_passphrase: identity_passphrase_kept,
        done,
    } = form;
    let (default_width, max_content_height) = host_dialog_bounds(&parent);
    // The form is tall: the dialog must be resizable and scroll on small screens.
    let window = dialog_with_resizable(
        &parent,
        if editing.is_some() {
            text("Edit host", "Редактировать узел")
        } else {
            text("New host", "Новый узел")
        },
        default_width,
        true,
    );
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let form = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let grid = grid();

    let name = field(
        &initial.name,
        text("label shown in the list", "подпись в списке"),
    );
    host_row(&grid, 0, text("Name", "Имя"), &name);

    let group = field(
        initial.group.as_deref().unwrap_or(""),
        text("no group", "без группы"),
    );
    let pick = gtk4::MenuButton::new();
    pick.set_child(Some(&crate::tabler_icons::named_image(
        "korterm-tabler-chevron-down-symbolic",
    )));
    crate::chrome::set_tooltip(&pick, text("Existing groups", "Существующие группы"));
    pick.set_sensitive(!groups.is_empty());
    let popover = gtk4::Popover::new();
    let list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    for existing in &groups {
        let button = gtk4::Button::with_label(existing);
        button.add_css_class("flat");
        if let Some(label) = button.child().and_downcast::<gtk4::Label>() {
            label.set_xalign(0.0);
        }
        let group = group.clone();
        let popover = popover.clone();
        let existing = existing.clone();
        button.connect_clicked(move |_| {
            group.set_text(&existing);
            popover.popdown();
        });
        list.append(&button);
    }
    popover.set_child(Some(&list));
    pick.set_popover(Some(&popover));
    let group_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    group_row.append(&group);
    group_row.append(&pick);
    host_row(&grid, 1, text("Group", "Группа"), &group_row);

    let address = field(
        &initial.host,
        text("host name or IP address", "имя узла или IP-адрес"),
    );
    host_row(&grid, 2, text("Address", "Адрес"), &address);
    let user = field(
        initial.user.as_deref().unwrap_or(""),
        text("optional", "необязательно"),
    );
    host_row(&grid, 3, text("User", "Пользователь"), &user);

    let password = gtk4::PasswordEntry::new();
    password.set_hexpand(true);
    password.set_show_peek_icon(true);
    password.set_activates_default(true);
    host_row(&grid, 4, text("Password", "Пароль"), &password);
    let password_status = gtk4::Label::new(None);
    password_status.set_xalign(0.0);
    password_status.set_hexpand(true);
    password_status.set_wrap(true);
    password_status.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    password_status.set_width_chars(1);
    password_status.set_max_width_chars(40);
    password_status.add_css_class("dim-label");
    let forget = gtk4::Button::with_label(text("Forget", "Удалить"));
    crate::chrome::set_tooltip(
        &forget,
        text("Delete the saved password", "Удалить сохранённый пароль"),
    );
    let status_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    status_row.append(&password_status);
    status_row.append(&forget);
    grid.attach(&status_row, 1, 5, 1, 1);

    let port = field(
        &initial.port.map(|p| p.to_string()).unwrap_or_default(),
        "22",
    );
    host_row(&grid, 6, text("Port", "Порт"), &port);

    let identity = field(
        &initial
            .identity_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        "~/.ssh/id_ed25519",
    );
    let browse = gtk4::Button::with_label("…");
    crate::chrome::set_tooltip(&browse, text("Choose a key file", "Выбрать файл ключа"));
    {
        let identity = identity.clone();
        let window = window.clone();
        let ssh_dir = paths.home.join(".ssh");
        browse.connect_clicked(move |_| {
            let chooser = gtk4::FileDialog::new();
            chooser.set_title(text("Identity file", "Файл ключа"));
            chooser.set_initial_folder(Some(&gio::File::for_path(&ssh_dir)));
            let identity = identity.clone();
            chooser.open(Some(&window), gio::Cancellable::NONE, move |result| {
                if let Some(path) = result.ok().and_then(|file| file.path()) {
                    identity.set_text(&path.to_string_lossy());
                }
            });
        });
    }
    let identity_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    identity_row.append(&identity);
    identity_row.append(&browse);
    host_row(&grid, 7, text("Identity file", "Файл ключа"), &identity_row);

    let identity_passphrase = gtk4::PasswordEntry::new();
    identity_passphrase.set_hexpand(true);
    identity_passphrase.set_show_peek_icon(true);
    identity_passphrase.set_activates_default(true);
    host_row(
        &grid,
        8,
        text("Key passphrase", "Ключевая фраза"),
        &identity_passphrase,
    );
    let identity_passphrase_status = gtk4::Label::new(None);
    identity_passphrase_status.set_xalign(0.0);
    identity_passphrase_status.set_hexpand(true);
    identity_passphrase_status.set_wrap(true);
    identity_passphrase_status.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    identity_passphrase_status.set_width_chars(1);
    identity_passphrase_status.set_max_width_chars(40);
    identity_passphrase_status.add_css_class("dim-label");
    let forget_identity_passphrase = gtk4::Button::with_label(text("Forget", "Удалить"));
    crate::chrome::set_tooltip(
        &forget_identity_passphrase,
        text(
            "Delete the saved key passphrase",
            "Удалить сохранённую ключевую фразу",
        ),
    );
    let identity_status_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    identity_status_row.append(&identity_passphrase_status);
    identity_status_row.append(&forget_identity_passphrase);
    grid.attach(&identity_status_row, 1, 9, 1, 1);

    let jump = field(
        initial.jump.as_deref().unwrap_or(""),
        text(
            "another host, or user@host",
            "другой узел или пользователь@узел",
        ),
    );
    host_row(&grid, 10, text("Jump host", "Промежуточный узел"), &jump);
    form.append(&grid);

    let hint = gtk4::Label::new(Some(if editable {
        text(
            "Hosts are stored in ~/.ssh/config. A copy of the file as it was before this session's \
             changes is kept as config.korterm.bak.\n\nA password goes into the system keyring. \
              Without one, it is not saved. It is typed for you \
             once, when ssh asks for it. Key passphrases are stored only in the system keyring \
             and are used only for the exact identity file shown above.",
            "Узлы хранятся в ~/.ssh/config. Копия файла до изменений в этом сеансе сохраняется \
             как config.korterm.bak.\n\nПароль помещается в системное хранилище ключей. Если \
              оно недоступно, пароль не сохраняется. \
             Пароль вводится автоматически один раз, когда его запрашивает ssh. Ключевые фразы \
             хранятся только в системном хранилище ключей и используются только для указанного \
             выше файла ключа.",
        )
    } else {
        text(
            "This host shares a Host line with others in ~/.ssh/config, so it cannot be changed \
             here.",
            "Этот узел находится в одной строке Host с другими узлами в ~/.ssh/config, поэтому \
             здесь его нельзя изменить.",
        )
    }));
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    hint.set_width_chars(1);
    hint.set_max_width_chars(60);
    hint.add_css_class("dim-label");
    hint.set_margin_top(8);
    hint.set_margin_start(12);
    hint.set_margin_end(12);
    form.append(&hint);

    // The buttons stay in place; only the fields scroll. The window opens at the height of the
    // form (capped for small screens) and can be made smaller.
    let scroller = gtk4::ScrolledWindow::new();
    scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(max_content_height);
    scroller.set_hexpand(true);
    scroller.set_vexpand(true);
    scroller.set_child(Some(&form));
    column.append(&scroller);

    let (save, error) = footer(&window, &column);
    save.set_sensitive(editable);
    let first = name.clone();
    let state = Rc::new(HostState {
        window: window.downgrade(),
        paths,
        editing: RefCell::new(editing),
        kept: Cell::new(kept),
        identity_passphrase_kept: RefCell::new(identity_passphrase_kept),
        done,
        name,
        group,
        address,
        user,
        port,
        identity,
        identity_passphrase,
        identity_passphrase_status,
        forget_identity_passphrase: forget_identity_passphrase.clone(),
        jump,
        password,
        password_status,
        forget: forget.clone(),
        error,
        save: save.clone(),
    });
    state.show_password_status();
    state.show_identity_passphrase_status();
    {
        let weak = Rc::downgrade(&state);
        state.identity.connect_changed(move |_| {
            if let Some(state) = weak.upgrade() {
                state.show_identity_passphrase_status();
            }
        });
    }
    // The buttons live in the window and the handlers must not keep the state alive in turn.
    {
        let weak = Rc::downgrade(&state);
        save.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                glib::spawn_future_local(save_flow(state));
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        forget.connect_clicked(move |_| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let Some(name) = state.editing.borrow().clone() else {
                return;
            };
            state.forget.set_sensitive(false);
            state.forget_identity_passphrase.set_sensitive(false);
            state.save.set_sensitive(false);
            glib::spawn_future_local(async move {
                match passwords::forget(&state.paths, &name, state.kept.get()).await {
                    Ok(()) => {
                        state.kept.set(None);
                        state.error.set_label("");
                        (state.done)();
                    }
                    Err(err) => state.error.set_label(&if is_russian() {
                        format!("Не удалось удалить пароль: {err}")
                    } else {
                        format!("The password was not deleted: {err}")
                    }),
                }
                state.show_password_status();
                state.forget.set_sensitive(true);
                state.forget_identity_passphrase.set_sensitive(true);
                state.save.set_sensitive(editable);
            });
        });
    }
    {
        let weak = Rc::downgrade(&state);
        forget_identity_passphrase.connect_clicked(move |_| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let Some(name) = state.editing.borrow().clone() else {
                return;
            };
            let binding = state.identity_passphrase_kept.borrow().clone();
            state.forget_identity_passphrase.set_sensitive(false);
            state.forget.set_sensitive(false);
            state.save.set_sensitive(false);
            glib::spawn_future_local(async move {
                match passwords::forget_identity_passphrase(&state.paths, &name, binding.as_ref())
                    .await
                {
                    Ok(()) => {
                        *state.identity_passphrase_kept.borrow_mut() = None;
                        state.error.set_label("");
                        (state.done)();
                    }
                    Err(err) => state.error.set_label(&if is_russian() {
                        format!("Не удалось удалить ключевую фразу: {err}")
                    } else {
                        format!("The key passphrase was not deleted: {err}")
                    }),
                }
                state.show_identity_passphrase_status();
                state.forget_identity_passphrase.set_sensitive(true);
                state.forget.set_sensitive(true);
                state.save.set_sensitive(editable);
            });
        });
    }
    {
        // This handler is what keeps the state alive: it belongs to the window, so the state
        // lives as long as the window does, and the handlers of the buttons (which hold it only
        // weakly, as they are inside the window) find it. The state does not own the window, so
        // there is no cycle. A password that was typed and not saved does not stay in the field.
        let state = Rc::clone(&state);
        window.connect_close_request(move |_| {
            state.password.set_text("");
            state.identity_passphrase.set_text("");
            glib::Propagation::Proceed
        });
    }
    window.set_child(Some(&column));
    window.present();
    first.grab_focus();
    window
}

fn to_rgba(hex: &str) -> gdk::RGBA {
    let [r, g, b] = parse_color(hex).unwrap_or([136, 192, 208]);
    gdk::RGBA::new(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    )
}

fn to_hex(color: &gdk::RGBA) -> String {
    let channel = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(color.red()),
        channel(color.green()),
        channel(color.blue())
    )
}

pub fn group_dialog(form: GroupForm) {
    let GroupForm {
        parent,
        paths,
        existing,
        done,
    } = form;
    let window = dialog(
        &parent,
        if existing.is_some() {
            text("Edit group", "Редактировать группу")
        } else {
            text("New group", "Новая группа")
        },
        380,
    );
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let grid = grid();

    let name = field(
        existing.as_ref().map_or("", |(name, _, _)| name.as_str()),
        text("group name", "имя группы"),
    );
    row(&grid, 0, text("Name", "Имя"), &name);

    let explicit = existing.as_ref().and_then(|(_, color, _)| color.clone());
    let start = existing
        .as_ref()
        .map_or_else(|| auto_color("").to_string(), |(_, _, shown)| shown.clone());
    let button = gtk4::ColorDialogButton::new(Some(gtk4::ColorDialog::new()));
    button.set_rgba(&to_rgba(&start));
    button.set_sensitive(explicit.is_some());
    let auto = gtk4::CheckButton::with_label(text("Automatic colour", "Автоматический цвет"));
    auto.set_active(explicit.is_none());
    {
        let button = button.clone();
        auto.connect_toggled(move |auto| button.set_sensitive(!auto.is_active()));
    }
    let colors = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    colors.append(&button);
    colors.append(&auto);
    row(&grid, 1, text("Colour", "Цвет"), &colors);
    column.append(&grid);

    let (save, error) = footer(&window, &column);
    let first = name.clone();
    {
        let window = window.downgrade();
        let old = existing.map(|(name, _, _)| name);
        save.connect_clicked(move |_| {
            let new_name = name.text().trim().to_string();
            let color = (!auto.is_active()).then(|| to_hex(&button.rgba()));
            let result = store::update_meta(&paths, |meta| {
                match &old {
                    Some(old) => meta.rename_group(old, &new_name)?,
                    None => {
                        if meta.group(&new_name).is_some() {
                            return Err(Error::Invalid(if is_russian() {
                                format!("группа '{new_name}' уже существует")
                            } else {
                                format!("group '{new_name}' already exists")
                            }));
                        }
                        meta.add_group(&new_name);
                    }
                }
                meta.set_color(&new_name, color.as_deref())
            });
            match result {
                Ok(()) => {
                    if let Some(window) = window.upgrade() {
                        window.close();
                    }
                    done();
                }
                Err(err) => error.set_label(&format!(
                    "{}: {err}",
                    text("The group was not saved", "Не удалось сохранить группу")
                )),
            }
        });
    }
    window.set_child(Some(&column));
    window.present();
    first.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_round_trip_through_gdk() {
        for hex in ["#88c0d0", "#000000", "#ffffff", "#bf616a"] {
            assert_eq!(to_hex(&to_rgba(hex)), hex);
        }
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_host_dialog_is_resizable_and_compact() {
        gtk4::init().expect("VM GTK display");
        let parent = gtk4::Window::new();
        parent.set_default_size(900, 650);
        parent.present();
        let initial = Host {
            name: "example".into(),
            host: "example.com".into(),
            user: Some("alice".into()),
            port: Some(22),
            identity_file: Some(PathBuf::from("/home/alice/.ssh/id_ed25519_example.pub")),
            jump: Some("bastion".into()),
            group: Some("Work".into()),
        };
        let window = build_host_dialog(HostForm {
            parent: parent.clone(),
            paths: Paths::new(
                std::path::Path::new("/tmp/opencode/host-dialog-cfg"),
                std::path::Path::new("/tmp/opencode/host-dialog-home"),
            ),
            editing: Some("example".into()),
            initial,
            editable: true,
            groups: vec!["Work".into()],
            password: None,
            identity_passphrase: None,
            done: Rc::new(|| {}),
        });
        let until = std::time::Instant::now() + std::time::Duration::from_millis(400);
        while std::time::Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(window.is_resizable(), "host dialog must be resizable");
        let (min_w, nat_w, _, _) = window.measure(gtk4::Orientation::Horizontal, -1);
        let (min_h, _, _, _) = window.measure(gtk4::Orientation::Vertical, 520);
        assert!(
            min_w <= 460,
            "host dialog minimum width must allow shrinking, got {min_w} (natural {nat_w})"
        );
        assert!(
            window.width() <= 640,
            "host dialog opened too wide: {} (min {min_w}, nat {nat_w})",
            window.width()
        );
        assert!(
            min_h <= 360,
            "host dialog minimum height must allow shrinking via scroll, got {min_h}"
        );
        window.close();
        parent.close();
    }
}
