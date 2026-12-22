//! The settings window of the AI assistant plugin: the profiles of `ai.yaml` (provider, model,
//! address), the API key in Secret Service, and an explicit connection check. The changes save
//! to `ai.yaml` at once, as the quick commands do; the toggle key goes through `Edit`.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;

use korterm_ai::profiles::{self, Profile, Profiles, ProviderKind};

use crate::i18n::text;
use crate::prefs::{grid, row, shortcut_buttons, Edit};
use crate::settings::Settings;

/// A starting point for a new profile: provider, address and model are filled in.
struct Preset {
    name_en: &'static str,
    name_ru: &'static str,
    provider: ProviderKind,
    endpoint: &'static str,
    model: &'static str,
}

const PRESETS: [Preset; 4] = [
    Preset {
        name_en: "OpenAI",
        name_ru: "OpenAI",
        provider: ProviderKind::OpenAi,
        endpoint: "https://api.openai.com/v1",
        model: "gpt-4o-mini",
    },
    Preset {
        name_en: "OpenRouter",
        name_ru: "OpenRouter",
        provider: ProviderKind::OpenAi,
        endpoint: "https://openrouter.ai/api/v1",
        model: "openrouter/auto",
    },
    Preset {
        name_en: "Local model (Ollama)",
        name_ru: "Локальная модель (Ollama)",
        provider: ProviderKind::OpenAi,
        endpoint: "http://localhost:11434/v1",
        model: "",
    },
    Preset {
        name_en: "Mock (offline test)",
        name_ru: "Макет (офлайн-тест)",
        provider: ProviderKind::Mock,
        endpoint: "",
        model: "",
    },
];

fn preset_name(preset: &Preset) -> &'static str {
    text(preset.name_en, preset.name_ru)
}

/// Owned by widget handlers, not by the worker or polling source.
struct ConnectionCheck(korterm_ai::providers::Cancel);

impl Drop for ConnectionCheck {
    fn drop(&mut self) {
        self.0.stop();
    }
}

fn connection_check_owner(check: &gtk4::Button) -> Rc<RefCell<Option<ConnectionCheck>>> {
    let active: Rc<RefCell<Option<ConnectionCheck>>> = Rc::new(RefCell::new(None));
    let unmap_active = Rc::clone(&active);
    check.connect_unmap(move |_| {
        unmap_active.borrow_mut().take();
    });
    active
}

fn cancel_active_check(active: &Weak<RefCell<Option<ConnectionCheck>>>) {
    if let Some(active) = active.upgrade() {
        active.borrow_mut().take();
    }
}

fn connection_check_matches(
    current: Option<&Profile>,
    credential_id: &str,
    ignore_tls_verify: bool,
) -> bool {
    current.is_some_and(|profile| {
        crate::keyring::ai_credential_id(profile) == credential_id
            && profile.ignore_tls_verify == ignore_tls_verify
    })
}

type RebuildSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type WeakRebuildSlot = Weak<RefCell<Option<Rc<dyn Fn()>>>>;

fn invoke_rebuild(slot: &WeakRebuildSlot) {
    let rebuild = slot.upgrade().and_then(|slot| slot.borrow().clone());
    if let Some(rebuild) = rebuild {
        rebuild();
    }
}

fn own_rebuild(widget: &impl IsA<gtk4::Widget>, slot: RebuildSlot) {
    // The widget owns the slot for its entire lifetime, including while unmapped.
    // Callbacks in the slot must only hold weak widget/slot references.
    widget.connect_map(move |_| {
        let _keep_alive = &slot;
    });
}

fn profile_entry(text: &str, on_commit: impl Fn(String) + Clone + 'static) -> gtk4::Entry {
    let entry = gtk4::Entry::new();
    entry.set_text(text);
    entry.set_hexpand(true);
    let activate = on_commit.clone();
    entry.connect_activate(move |entry| activate(entry.text().to_string()));
    let focus = gtk4::EventControllerFocus::new();
    let weak = entry.downgrade();
    focus.connect_leave(move |_| {
        if let Some(entry) = weak.upgrade() {
            on_commit(entry.text().to_string());
        }
    });
    entry.add_controller(focus);
    entry
}

thread_local! {
    /// Set by permission switches in this window, so the next save keeps their value.
    static AGENT_FLAGS_CHANGED: Cell<bool> = const { Cell::new(false) };
    static FETCH_FLAG_CHANGED: Cell<bool> = const { Cell::new(false) };
    // Shared by all panel/settings instances on GTK's main thread. A later re-enable
    // must not revive confirmations opened before an explicit permission revocation.
    static COMMAND_AUTHORIZATION_GENERATION: Cell<u64> = const { Cell::new(0) };
}

pub(crate) fn invalidate_command_authorizations() {
    COMMAND_AUTHORIZATION_GENERATION.with(|generation| {
        generation.set(generation.get().wrapping_add(1));
    });
}

pub(crate) fn command_authorization_generation() -> u64 {
    COMMAND_AUTHORIZATION_GENERATION.with(Cell::get)
}

/// Builds the content of the plugin's settings window (see `plugins::PLUGINS`).
pub fn configure(state: &Rc<RefCell<Settings>>, edit: &Edit) -> gtk4::Widget {
    let path = crate::settings::config_dir().map(|dir| profiles::default_path(&dir));
    let profiles = Rc::new(RefCell::new(
        path.as_ref()
            .map(|path| Profiles::load(path).unwrap_or_default())
            .unwrap_or_default(),
    ));
    let save = profile_save_callback(&profiles, path);

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.set_hexpand(true);
    column.set_vexpand(true);
    column.append(&crate::plugins::startup_panel_bar(
        state.borrow().ai_assistant_panel_visible,
        edit,
        |s, on| s.ai_assistant_panel_visible = on,
    ));
    column.append(&profile_editor(state, edit, profiles, save));
    column.upcast()
}

fn profile_save_callback(
    profiles: &Rc<RefCell<Profiles>>,
    path: Option<std::path::PathBuf>,
) -> Rc<dyn Fn()> {
    let profiles = Rc::clone(profiles);
    Rc::new(move || {
        let Some(path) = &path else {
            return;
        };
        // A fetch toggle must not overwrite search/command permissions changed in the panel.
        let agent_changed = AGENT_FLAGS_CHANGED.with(|changed| changed.replace(false));
        let fetch_changed = FETCH_FLAG_CHANGED.with(|changed| changed.replace(false));
        if let Ok(disk) = Profiles::load(path) {
            let mut profiles = profiles.borrow_mut();
            if !agent_changed {
                profiles.agent.web_search.enabled = disk.agent.web_search.enabled;
                profiles.agent.run_command = disk.agent.run_command;
            }
            if !fetch_changed {
                profiles.agent.web_fetch = disk.agent.web_fetch;
            }
        }
        if let Err(err) = profiles.borrow().save(path) {
            eprintln!("korterm: cannot save the AI profiles: {err}");
        }
    })
}

fn profile_editor(
    state: &Rc<RefCell<Settings>>,
    edit: &Edit,
    profiles: Rc<RefCell<Profiles>>,
    save: Rc<dyn Fn()>,
) -> gtk4::Widget {
    let container = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    container.set_hexpand(true);
    container.set_vexpand(true);
    let selected = Rc::new(Cell::new(
        profiles
            .borrow()
            .list()
            .iter()
            .position(|p| p.id == profiles.borrow().active)
            .unwrap_or(0),
    ));
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    body.set_hexpand(true);
    body.set_vexpand(true);
    container.append(&body);
    let rebuild_slot: RebuildSlot = Rc::new(RefCell::new(None));
    let rebuild: Rc<dyn Fn()> = {
        let body = body.downgrade();
        let profiles = Rc::clone(&profiles);
        let selected = Rc::clone(&selected);
        let save = Rc::clone(&save);
        let state = Rc::clone(state);
        let edit = Rc::clone(edit);
        let rebuild_slot = Rc::downgrade(&rebuild_slot);
        Rc::new(move || {
            let Some(body) = body.upgrade() else {
                return;
            };
            let root = body.root();
            let restore_focus = root
                .as_ref()
                .is_some_and(|root| root.focus().is_some_and(|focus| focus.is_ancestor(&body)));
            // Removing the focused form lets GTK advance focus to the bottom of the
            // dialog and scroll there. Clear it before removal, then focus the new form.
            if restore_focus {
                root.as_ref().unwrap().set_focus(None::<&gtk4::Widget>);
            }
            let was_sensitive = body.is_sensitive();
            body.set_sensitive(false);
            while let Some(child) = body.first_child() {
                body.remove(&child);
            }
            let again: Rc<dyn Fn()> = {
                let rebuild_slot = rebuild_slot.clone();
                Rc::new(move || invoke_rebuild(&rebuild_slot))
            };
            let next = form(&profiles, &selected, &save, &state, &edit, &again);
            body.append(&next);
            body.set_sensitive(was_sensitive);
            if restore_focus {
                next.child_focus(gtk4::DirectionType::TabForward);
            }
        })
    };
    *rebuild_slot.borrow_mut() = Some(Rc::clone(&rebuild));
    rebuild();
    own_rebuild(&container, rebuild_slot);
    container.upcast()
}

/// The whole form for the selected profile. Changes write through `save` at once; `rebuild`
/// redraws the form after the profile list itself changed.
fn form(
    profiles: &Rc<RefCell<Profiles>>,
    selected: &Rc<Cell<usize>>,
    save: &Rc<dyn Fn()>,
    state: &Rc<RefCell<Settings>>,
    edit: &Edit,
    rebuild: &Rc<dyn Fn()>,
) -> gtk4::Widget {
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let profile_grid = grid();
    let list = profiles.borrow().list().to_vec();
    let at = selected.get().min(list.len().saturating_sub(1));
    let Some(profile) = list.get(at).cloned() else {
        let empty = gtk4::Label::new(Some(text("No profiles.", "Профилей нет.")));
        empty.set_margin_top(12);
        column.append(&empty);
        return column.upcast();
    };

    // The profile picker: a drop-down of names; the active profile is used by the panel.
    let names: Vec<String> = list.iter().map(|p| p.name.clone()).collect();
    let picker =
        gtk4::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
    picker.set_selected(at as u32);
    // True while the typed name replaces the shown one; the selection changes then are not the
    // user's choice.
    let renaming = Rc::new(Cell::new(false));
    {
        let profiles = Rc::clone(profiles);
        let selected = Rc::clone(selected);
        let save = Rc::clone(save);
        let rebuild = Rc::clone(rebuild);
        let renaming = Rc::clone(&renaming);
        picker.connect_selected_notify(move |dropdown| {
            if renaming.get() {
                return;
            }
            let at = dropdown.selected() as usize;
            if at >= profiles.borrow().list().len() {
                return;
            }
            if selected.replace(at) == at {
                return;
            }
            let id = profiles
                .borrow()
                .list()
                .get(at)
                .map(|profile| profile.id.clone());
            if let Some(id) = id {
                profiles.borrow_mut().active = id;
                save();
                rebuild();
            }
        });
    }
    row(&profile_grid, 0, text("Profile", "Профиль"), &picker);

    let name_field = profile_entry(&profile.name, {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        move |name| {
            update(&profiles, &id, |p| p.name = name.clone());
            save();
        }
    });
    // The picker shows the name while it is typed. The profile itself saves on Enter or when the
    // field loses focus.
    name_field.connect_changed({
        let picker = picker.downgrade();
        let renaming = Rc::clone(&renaming);
        move |entry| {
            let Some(picker) = picker.upgrade() else {
                return;
            };
            let Some(model) = picker
                .model()
                .and_then(|model| model.downcast::<gtk4::StringList>().ok())
            else {
                return;
            };
            let at = picker.selected();
            let shown = entry.text();
            let shown = if shown.trim().is_empty() {
                "…"
            } else {
                shown.as_str()
            };
            renaming.set(true);
            model.splice(at, 1, &[shown]);
            picker.set_selected(at);
            renaming.set(false);
        }
    });
    row(&profile_grid, 1, text("Name", "Название"), &name_field);

    let check = gtk4::Button::with_label(text("Check connection", "Проверить подключение"));
    check.set_halign(gtk4::Align::Start);
    check.set_margin_top(8);
    check.set_margin_start(12);
    let active = connection_check_owner(&check);
    let weak_active = Rc::downgrade(&active);

    let provider = gtk4::DropDown::from_strings(&[
        text("Mock (offline test)", "Макет (офлайн-тест)"),
        text("OpenAI-compatible API", "OpenAI-совместимый API"),
    ]);
    provider.set_selected(match profile.provider {
        ProviderKind::Mock => 0,
        ProviderKind::OpenAi => 1,
    });
    {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        let weak_active = weak_active.clone();
        provider.connect_selected_notify(move |dropdown| {
            cancel_active_check(&weak_active);
            let kind = match dropdown.selected() {
                1 => ProviderKind::OpenAi,
                _ => ProviderKind::Mock,
            };
            update(&profiles, &id, |p| p.provider = kind);
            save();
        });
    }
    row(&profile_grid, 2, text("Provider", "Провайдер"), &provider);

    let endpoint_field = profile_entry(&profile.endpoint, {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        let weak_active = weak_active.clone();
        move |endpoint| {
            let trimmed = endpoint.trim().to_string();
            let changed = credential_profile(&profiles, &id)
                .is_some_and(|profile| profile.endpoint != trimmed);
            if changed {
                cancel_active_check(&weak_active);
            }
            update(&profiles, &id, |p| p.endpoint = trimmed.clone());
            save();
        }
    });
    endpoint_field.set_placeholder_text(Some("https://api.openai.com/v1"));
    row(
        &profile_grid,
        3,
        text("API address", "Адрес API"),
        &endpoint_field,
    );

    let model_field = profile_entry(&profile.model, {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        move |model| {
            update(&profiles, &id, |p| p.model = model.trim().to_string());
            save();
        }
    });
    row(&profile_grid, 4, text("Model", "Модель"), &model_field);
    for field in [&name_field, &endpoint_field, &model_field] {
        field.set_width_chars(1);
        field.set_max_width_chars(24);
        field.set_hexpand(true);
    }

    // Provider search adapter: explicit wire format for the profile's search subrequest.
    let adapter = gtk4::DropDown::from_strings(&[
        text("Auto (by endpoint)", "Авто (по эндпоинту)"),
        text("OpenAI Responses", "OpenAI Responses"),
        text("OpenAI Chat Search", "OpenAI Chat Search"),
        text("Anthropic", "Anthropic"),
        text("Gemini", "Gemini"),
        text("OpenRouter", "OpenRouter"),
        text("AnyModel", "AnyModel"),
    ]);
    adapter.set_selected(
        korterm_ai::provider_search::SearchAdapter::ALL
            .iter()
            .position(|a| *a == profile.search_adapter)
            .unwrap_or(0) as u32,
    );
    {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        adapter.connect_selected_notify(move |dropdown| {
            if let Some(adapter) =
                korterm_ai::provider_search::SearchAdapter::ALL.get(dropdown.selected() as usize)
            {
                update(&profiles, &id, |p| p.search_adapter = *adapter);
                save();
            }
        });
    }
    row(
        &profile_grid,
        5,
        text("Search adapter", "Адаптер поиска"),
        &adapter,
    );

    // The API key: to Secret Service when it answers, otherwise only to memory.
    let key_field = gtk4::PasswordEntry::new();
    key_field.set_hexpand(true);
    key_field.set_placeholder_text(Some(text(
        "API key (not stored until Save)",
        "Ключ API (не хранится, пока не нажата «Сохранить»)",
    )));
    let key_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    key_box.append(&key_field);
    let key_save = gtk4::Button::with_label(text("Save", "Сохранить"));
    let key_forget = gtk4::Button::with_label(text("Forget", "Забыть"));
    key_box.append(&key_save);
    key_box.append(&key_forget);
    row(&profile_grid, 6, text("API key", "Ключ API"), &key_box);

    let ssh_hosts: Vec<String> = match (crate::settings::config_dir(), std::env::var_os("HOME")) {
        (Some(dir), Some(home)) => korterm_ssh::store::Inventory::load(
            &korterm_ssh::store::Paths::new(&dir, &std::path::PathBuf::from(home)),
        )
        .map(|inventory| {
            inventory
                .entries
                .into_iter()
                .map(|entry| entry.host.name)
                .collect()
        })
        .unwrap_or_default(),
        _ => Vec::new(),
    };
    let ssh_proxy = gtk4::CheckButton::with_label(text("Through SSH", "Через SSH"));
    ssh_proxy.set_active(profile.ssh_proxy.is_some());
    ssh_proxy.set_sensitive(!ssh_hosts.is_empty());
    let ssh_picker =
        gtk4::DropDown::from_strings(&ssh_hosts.iter().map(String::as_str).collect::<Vec<_>>());
    let selected_host = profile
        .ssh_proxy
        .as_ref()
        .and_then(|name| ssh_hosts.iter().position(|host| host == name))
        .unwrap_or(0);
    ssh_picker.set_selected(selected_host as u32);
    ssh_picker.set_sensitive(profile.ssh_proxy.is_some() && !ssh_hosts.is_empty());
    let ssh_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    ssh_box.append(&ssh_proxy);
    ssh_box.append(&ssh_picker);
    {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        let ssh_hosts = ssh_hosts.clone();
        let ssh_picker = ssh_picker.downgrade();
        let weak_active = weak_active.clone();
        ssh_proxy.connect_toggled(move |toggle| {
            let Some(ssh_picker) = ssh_picker.upgrade() else {
                return;
            };
            cancel_active_check(&weak_active);
            let enabled = toggle.is_active();
            ssh_picker.set_sensitive(enabled && !ssh_hosts.is_empty());
            let host = enabled
                .then(|| ssh_hosts.get(ssh_picker.selected() as usize).cloned())
                .flatten();
            update(&profiles, &id, |profile| profile.ssh_proxy = host);
            save();
        });
    }
    {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        let ssh_hosts = ssh_hosts.clone();
        let ssh_proxy = ssh_proxy.downgrade();
        let weak_active = weak_active.clone();
        ssh_picker.connect_selected_notify(move |picker| {
            let Some(ssh_proxy) = ssh_proxy.upgrade() else {
                return;
            };
            if !ssh_proxy.is_active() {
                return;
            }
            cancel_active_check(&weak_active);
            let host = ssh_hosts.get(picker.selected() as usize).cloned();
            update(&profiles, &id, |profile| profile.ssh_proxy = host);
            save();
        });
    }
    row(&profile_grid, 7, text("API route", "Маршрут API"), &ssh_box);

    let ignore_tls_verify = gtk4::CheckButton::with_label(text(
        "Ignore TLS verification (insecure)",
        "Игнорировать проверку TLS (небезопасно)",
    ));
    ignore_tls_verify.set_active(profile.ignore_tls_verify);
    if let Some(label) = ignore_tls_verify.child().and_downcast::<gtk4::Label>() {
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_width_chars(1);
        label.set_max_width_chars(44);
    }
    crate::chrome::set_tooltip(
        &ignore_tls_verify,
        text(
            "Skip TLS certificate and hostname verification for self-signed endpoints. Disabled by default; use only on trusted networks.",
            "Отключает проверку TLS-сертификата и имени хоста для самоподписанных адресов. Выключено по умолчанию; используйте только в доверенных сетях.",
        ),
    );
    {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        ignore_tls_verify.connect_toggled(move |toggle| {
            cancel_active_check(&weak_active);
            let enabled = toggle.is_active();
            update(&profiles, &id, |profile| {
                profile.ignore_tls_verify = enabled
            });
            save();
        });
    }
    row(
        &profile_grid,
        8,
        text("TLS certificate", "Сертификат TLS"),
        &ignore_tls_verify,
    );
    let outcome = gtk4::Label::new(None);
    outcome.set_xalign(0.0);
    outcome.set_wrap(true);
    outcome.add_css_class("dim-label");
    outcome.set_margin_start(12);

    column.append(&profile_grid);
    let offline = gtk4::Label::new(Some(text(
        "Mock runs offline with sample replies. API address, model, key and SSH route are not used. Select the API provider explicitly to configure a real connection.",
        "Макет работает офлайн с тестовыми ответами. Адрес API, модель, ключ и SSH не используются. Для реального подключения явно выберите API-провайдер.",
    )));
    offline.set_wrap(true);
    offline.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    offline.set_width_chars(1);
    offline.set_max_width_chars(56);
    offline.set_xalign(0.0);
    offline.set_margin_start(12);
    offline.set_margin_end(12);
    column.append(&offline);
    let api_actions = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    api_actions.append(&check);
    api_actions.append(&outcome);
    column.append(&api_actions);
    let api_fields: Vec<gtk4::Widget> = vec![
        endpoint_field.clone().upcast(),
        model_field.clone().upcast(),
        key_box.clone().upcast(),
        ssh_box.clone().upcast(),
        ignore_tls_verify.clone().upcast(),
        api_actions.upcast(),
    ];
    for field in &api_fields {
        field.set_sensitive(profile.provider == ProviderKind::OpenAi);
    }
    offline.set_visible(profile.provider == ProviderKind::Mock);
    let weak_fields: Vec<_> = api_fields.iter().map(|field| field.downgrade()).collect();
    let weak_offline = offline.downgrade();
    provider.connect_selected_notify(move |provider| {
        let online = provider.selected() == 1;
        for field in weak_fields.iter().filter_map(|field| field.upgrade()) {
            field.set_sensitive(online);
        }
        if let Some(offline) = weak_offline.upgrade() {
            offline.set_visible(!online);
        }
    });

    // New and forgotten profiles.
    let tools = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    tools.set_margin_top(8);
    tools.set_margin_start(12);
    let add = gtk4::MenuButton::builder()
        .label(text("Add profile", "Добавить профиль"))
        .build();
    let new_name = gtk4::Entry::new();
    new_name.set_hexpand(true);
    new_name.set_text(preset_name(&PRESETS[0]));
    let new_preset =
        gtk4::DropDown::from_strings(&PRESETS.iter().map(preset_name).collect::<Vec<_>>());
    let create = gtk4::Button::with_label(text("Create", "Создать"));
    create.add_css_class("suggested-action");
    {
        let popover = gtk4::Popover::new();
        let sheet = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        sheet.set_margin_top(8);
        sheet.set_margin_bottom(8);
        sheet.set_margin_start(8);
        sheet.set_margin_end(8);
        let preset_caption = gtk4::Label::new(Some(text("Preset", "Шаблон")));
        preset_caption.set_xalign(0.0);
        let name_caption = gtk4::Label::new(Some(text("Name", "Название")));
        name_caption.set_xalign(0.0);
        sheet.append(&preset_caption);
        sheet.append(&new_preset);
        sheet.append(&name_caption);
        sheet.append(&new_name);
        sheet.append(&create);
        popover.set_child(Some(&sheet));
        add.set_popover(Some(&popover));

        // The name follows the preset until the user types a name of their own.
        let typed = Rc::new(Cell::new(false));
        new_name.connect_changed({
            let typed = Rc::clone(&typed);
            move |entry| {
                if entry.has_focus() {
                    typed.set(true);
                }
            }
        });
        new_preset.connect_selected_notify({
            let new_name = new_name.downgrade();
            let typed = Rc::clone(&typed);
            move |dropdown| {
                if typed.get() {
                    return;
                }
                if let (Some(entry), Some(preset)) = (
                    new_name.upgrade(),
                    PRESETS.get(dropdown.selected() as usize),
                ) {
                    entry.set_text(preset_name(preset));
                }
            }
        });
        popover.connect_show({
            let new_name = new_name.downgrade();
            let new_preset = new_preset.downgrade();
            move |_| {
                typed.set(false);
                if let Some(preset) = new_preset.upgrade() {
                    preset.set_selected(0);
                }
                if let Some(entry) = new_name.upgrade() {
                    entry.set_text(preset_name(&PRESETS[0]));
                    entry.grab_focus();
                    entry.select_region(0, -1);
                }
            }
        });
        // Enter in the name field creates the profile.
        new_name.connect_activate({
            let create = create.downgrade();
            move |_| {
                if let Some(create) = create.upgrade() {
                    create.emit_clicked();
                }
            }
        });
    }
    let remove = gtk4::Button::with_label(text("Remove profile", "Удалить профиль"));
    remove.add_css_class("destructive-action");
    tools.append(&add);
    tools.append(&remove);
    column.append(&tools);

    // The panel toggle key, among the other plugin keys.
    let grid2 = grid();
    grid2.set_margin_top(8);
    let (key, reset) = shortcut_buttons(state, edit, "toggle-ai-panel", "F4");
    let keys = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    keys.append(&key);
    keys.append(&reset);
    row(
        &grid2,
        0,
        text(
            "Show or hide the assistant",
            "Показать или скрыть помощника",
        ),
        &keys,
    );
    let history_path = crate::settings::config_dir().map(|dir| dir.join("ai-history.json.zst"));
    let save_attachments = gtk4::CheckButton::with_label(text(
        "Store terminal attachment text in conversation history",
        "Сохранять текст терминальных вложений в истории диалогов",
    ));
    let history_setting = history_path
        .as_ref()
        .and_then(|path| korterm_ai::history::History::load(path).ok())
        .unwrap_or_default();
    save_attachments.set_active(history_setting.save_attachments);
    crate::chrome::set_tooltip(
        &save_attachments,
        text(
            "When disabled, attachment names remain but their terminal text is removed from the history file",
            "Если выключено, названия вложений остаются, но их терминальный текст удаляется из файла истории",
        ),
    );
    {
        let history_path = history_path.clone();
        save_attachments.connect_toggled(move |toggle| {
            let Some(path) = history_path.as_ref() else {
                return;
            };
            let mut history = korterm_ai::history::History::load(path).unwrap_or_default();
            history.save_attachments = toggle.is_active();
            if let Err(err) = history.save(path) {
                eprintln!("korterm: cannot save the AI history setting: {err}");
            }
        });
    }
    row(
        &grid2,
        1,
        text("Conversation privacy", "Приватность диалогов"),
        &save_attachments,
    );
    let retention = gtk4::SpinButton::with_range(0.0, 3650.0, 1.0);
    retention.set_value(f64::from(profiles.borrow().history_retention_days));
    retention.set_numeric(true);
    retention.set_halign(gtk4::Align::Start);
    retention.set_hexpand(false);
    retention.set_width_chars(5);
    if let Some(label) = save_attachments.child().and_downcast::<gtk4::Label>() {
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_width_chars(1);
        label.set_max_width_chars(30);
    }
    crate::chrome::set_tooltip(
        &retention,
        text(
            "Days to keep archived conversations. Zero disables automatic cleanup.",
            "Сколько дней хранить архивные диалоги. Ноль отключает автоматическую очистку.",
        ),
    );
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        retention.connect_value_changed(move |spin| {
            profiles.borrow_mut().history_retention_days = spin.value() as u32;
            save();
        });
    }
    row(
        &grid2,
        2,
        text("History retention (days)", "Срок хранения истории (дни)"),
        &retention,
    );
    let send_on_enter = gtk4::CheckButton::with_label(text(
        "Send with Enter (Shift+Enter adds a line)",
        "Отправлять по Enter (Shift+Enter — новая строка)",
    ));
    send_on_enter.set_active(profiles.borrow().send_on_enter);
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        send_on_enter.connect_toggled(move |toggle| {
            profiles.borrow_mut().send_on_enter = toggle.is_active();
            save();
        });
    }
    row(&grid2, 5, text("Chat input", "Ввод в чате"), &send_on_enter);
    let allow_command_insert = gtk4::CheckButton::with_label(text(
        "Enable Insert in assistant command cards",
        "Включить Insert в блоках команд ассистента",
    ));
    allow_command_insert.set_active(profiles.borrow().allow_command_insert);
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        allow_command_insert.connect_toggled(move |toggle| {
            if !toggle.is_active() {
                invalidate_command_authorizations();
            }
            profiles.borrow_mut().allow_command_insert = toggle.is_active();
            save();
        });
    }
    row(
        &grid2,
        6,
        text("Command actions", "Действия команд"),
        &allow_command_insert,
    );
    let allow_command_run = gtk4::CheckButton::with_label(text(
        "Enable Run in assistant command cards",
        "Включить Run в блоках команд ассистента",
    ));
    allow_command_run.set_active(profiles.borrow().allow_command_run);
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        allow_command_run.connect_toggled(move |toggle| {
            if !toggle.is_active() {
                invalidate_command_authorizations();
            }
            profiles.borrow_mut().allow_command_run = toggle.is_active();
            save();
        });
    }
    row(
        &grid2,
        7,
        text("Command actions", "Действия команд"),
        &allow_command_run,
    );
    let privacy = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    privacy.append(&grid2);
    let note = gtk4::Label::new(Some(text(
        "The key goes to the system's Secret Service, never into a file; if the service is \
         unavailable, the key is kept only in memory until KorTerm closes. “Check connection” \
         is the only network action of this window, and it runs only when clicked. Profiles and \
         the panel width live in ai.yaml next to config.yaml. Conversation history is compressed, \
         not encrypted; disabling attachment storage rewrites it without terminal fragment bodies.",
        "Ключ сохраняется в системный Secret Service и никогда не попадает в файл; если служба \
         недоступна, ключ хранится только в памяти до закрытия KorTerm. «Проверить подключение» — \
         единственное сетевое действие этого окна, и оно выполняется только по нажатию. Профили \
         и ширина панели хранятся в ai.yaml рядом с config.yaml. История диалогов сжата, но не \
         зашифрована; отключение хранения вложений переписывает её без тел терминальных фрагментов.",
    )));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.set_width_chars(1);
    note.set_max_width_chars(56);
    note.add_css_class("dim-label");
    note.set_margin_top(8);
    note.set_margin_start(12);
    note.set_margin_end(12);
    privacy.append(&note);

    // Wiring: key storage. Capture the current destination at click time, before any await.
    {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let outcome = outcome.clone();
        let key_field = key_field.clone();
        key_save.connect_clicked(move |_| {
            let Some(profile) = credential_profile(&profiles, &id) else { return; };
            let credential_id = crate::keyring::ai_credential_id(&profile);
            let key = key_field.text().to_string();
            if key.trim().is_empty() {
                return;
            }
            key_field.set_text("");
            let outcome = outcome.clone();
            glib::spawn_future_local(async move {
                let stored = match crate::keyring::store_ai_api_key(&profile, &key).await {
                    Ok(()) => {
                        crate::ai_panel::memory_keys().borrow_mut().remove(&credential_id);
                        text("The key is in Secret Service.", "Ключ сохранён в Secret Service.").to_string()
                    },
                    Err(err) if err.is_unavailable() => {
                        crate::ai_panel::memory_keys()
                            .borrow_mut()
                            .insert(credential_id.clone(), zeroize::Zeroizing::new(key.clone()));
                        text(
                            "Secret Service is unavailable; the key is kept in memory until KorTerm closes.",
                            "Secret Service недоступен; ключ хранится в памяти до закрытия KorTerm.",
                        )
                        .to_string()
                    }
                    Err(err) => format!("{}: {err}", text("The key was not stored", "Ключ не сохранён")),
                };
                outcome.set_label(&stored);
            });
        });
    }
    {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let outcome = outcome.clone();
        key_forget.connect_clicked(move |_| {
            let Some(profile) = credential_profile(&profiles, &id) else {
                return;
            };
            crate::ai_panel::memory_keys()
                .borrow_mut()
                .remove(&crate::keyring::ai_credential_id(&profile));
            let outcome = outcome.clone();
            glib::spawn_future_local(async move {
                if let Err(err) = crate::keyring::remove_ai_api_key(&profile).await {
                    if !err.is_unavailable() {
                        outcome.set_label(&format!(
                            "{}: {err}",
                            text("The key was not removed", "Ключ не удалён")
                        ));
                        return;
                    }
                }
                outcome.set_label(text("The key is forgotten.", "Ключ забыт."));
            });
        });
    }

    // The widget owns cancellation; workers and polling sources never own the widget.
    {
        let profiles = Rc::clone(profiles);
        let state = Rc::downgrade(state);
        let id = profile.id.clone();
        let outcome = outcome.downgrade();
        check.connect_clicked(move |button| {
            let Some(profile) = credential_profile(&profiles, &id) else {
                return;
            };
            let Some(label) = outcome.upgrade() else {
                return;
            };
            if profile.provider != ProviderKind::OpenAi {
                label.set_label(text(
                    "The mock provider is offline by definition; nothing to check.",
                    "Макет-провайдер по определению офлайн; проверять нечего.",
                ));
                return;
            }
            let cancel = korterm_ai::providers::Cancel::default();
            active.borrow_mut().replace(ConnectionCheck(cancel.clone()));
            button.set_sensitive(false);
            label.set_label(text("Checking…", "Проверка…"));
            let (tx, rx) = mpsc::channel::<Result<(), String>>();
            let weak_button = button.downgrade();
            let weak_label = outcome.clone();
            let weak_profiles = Rc::downgrade(&profiles);
            let async_profiles = Rc::downgrade(&profiles);
            let weak_state = state.clone();
            let credential_id = crate::keyring::ai_credential_id(&profile);
            let async_credential_id = credential_id.clone();
            let initial_ignore_tls_verify = profile.ignore_tls_verify;
            let profile_id = profile.id.clone();
            let async_profile_id = profile_id.clone();
            let polling_cancel = cancel.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                let current = weak_profiles
                    .upgrade()
                    .and_then(|profiles| credential_profile(&profiles, &profile_id));
                let enabled = weak_state
                    .upgrade()
                    .is_some_and(|state| state.borrow().ai_assistant);
                let button = weak_button.upgrade();
                let label = weak_label.upgrade();
                if polling_cancel.is_stopped()
                    || !enabled
                    || !connection_check_matches(
                        current.as_ref(),
                        &credential_id,
                        initial_ignore_tls_verify,
                    )
                    || !button.as_ref().is_some_and(|button| button.is_mapped())
                    || label.is_none()
                {
                    polling_cancel.stop();
                    if let Some(button) = button {
                        button.set_sensitive(true);
                    }
                    return glib::ControlFlow::Break;
                }
                let button = button.expect("checked above");
                let label = label.expect("checked above");
                match rx.try_recv() {
                    Ok(result) => {
                        match result {
                            Ok(()) => label.set_label(text(
                                "The provider answered; the address and the key look right.",
                                "Провайдер ответил; адрес и ключ выглядят верными.",
                            )),
                            Err(err) => label.set_label(&err),
                        }
                        button.set_sensitive(true);
                        glib::ControlFlow::Break
                    }
                    Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        button.set_sensitive(true);
                        glib::ControlFlow::Break
                    }
                }
            });
            glib::spawn_future_local(async move {
                let result = crate::keyring::lookup_ai_api_key(&profile).await;
                let current = async_profiles
                    .upgrade()
                    .and_then(|profiles| credential_profile(&profiles, &async_profile_id));
                if cancel.is_stopped()
                    || !connection_check_matches(
                        current.as_ref(),
                        &async_credential_id,
                        initial_ignore_tls_verify,
                    )
                {
                    cancel.stop();
                    return;
                }
                let key = match result {
                    Ok(key) => key,
                    Err(err) if err.is_unavailable() => crate::ai_panel::memory_keys()
                        .borrow()
                        .get(&async_credential_id)
                        .cloned(),
                    Err(err) => {
                        let _ = tx.send(Err(format!(
                            "{}: {err}",
                            text(
                                "Could not read the API key",
                                "Не удалось прочитать ключ API"
                            )
                        )));
                        return;
                    }
                };
                let config_dir = crate::settings::config_dir();
                std::thread::spawn(move || {
                    let _ = tx.send(check_profile_connection(
                        &profile,
                        key.as_deref().map(String::as_str),
                        config_dir,
                        &cancel,
                    ));
                });
            });
        });
    }

    // Wiring: profile list changes.
    {
        let profiles = Rc::clone(profiles);
        let selected = Rc::clone(selected);
        let save = Rc::clone(save);
        let rebuild = Rc::clone(rebuild);
        let new_name = new_name.downgrade();
        let new_preset = new_preset.downgrade();
        let add = add.downgrade();
        create.connect_clicked(move |_| {
            let (Some(new_name), Some(new_preset)) = (new_name.upgrade(), new_preset.upgrade())
            else {
                return;
            };
            let preset = &PRESETS[(new_preset.selected() as usize).min(PRESETS.len() - 1)];
            let typed = new_name.text().trim().to_string();
            let name = if typed.is_empty() {
                preset_name(preset).to_string()
            } else {
                typed
            };
            let mut unique = String::from("profile");
            let mut n = 1;
            while profiles.borrow().list().iter().any(|p| p.id == unique) {
                n += 1;
                unique = format!("profile-{n}");
            }
            let profile = Profile {
                id: unique.clone(),
                name,
                provider: preset.provider,
                endpoint: preset.endpoint.to_string(),
                model: preset.model.to_string(),
                ssh_proxy: None,
                ignore_tls_verify: false,
                search_adapter: korterm_ai::provider_search::SearchAdapter::Auto,
            };
            if let Some(add) = add.upgrade().filter(|add| add.is_mapped()) {
                add.popdown();
            }
            profiles.borrow_mut().upsert(profile);
            profiles.borrow_mut().active = unique;
            save();
            let last = profiles.borrow().list().len().saturating_sub(1);
            selected.set(last);
            rebuild();
        });
    }
    {
        let profiles = Rc::clone(profiles);
        let id = profile.id.clone();
        let save = Rc::clone(save);
        let selected = Rc::clone(selected);
        let rebuild = Rc::clone(rebuild);
        remove.connect_clicked(move |_| {
            let id = id.clone();
            if let Some(profile) = credential_profile(&profiles, &id) {
                crate::ai_panel::memory_keys()
                    .borrow_mut()
                    .remove(&crate::keyring::ai_credential_id(&profile));
                glib::spawn_future_local(async move {
                    let _ = crate::keyring::remove_ai_api_key(&profile).await;
                });
            }
            profiles.borrow_mut().remove(&id);
            save();
            selected.set(0);
            rebuild();
        });
    }

    let notebook = gtk4::Notebook::new();
    notebook.set_scrollable(true);
    notebook.set_hexpand(true);
    notebook.set_vexpand(true);
    notebook.append_page(
        &scrolled_tab(&column),
        Some(&gtk4::Label::new(Some(text("Connection", "Подключение")))),
    );
    notebook.append_page(
        &scrolled_tab(&privacy),
        Some(&gtk4::Label::new(Some(text(
            "Privacy & shortcut",
            "Приватность и клавиши",
        )))),
    );
    notebook.append_page(
        &scrolled_tab(&prompt_library()),
        Some(&gtk4::Label::new(Some(text(
            "Selection prompts",
            "Промпты выделения",
        )))),
    );
    notebook.append_page(
        &scrolled_tab(&assistant_preferences(profiles, save)),
        Some(&gtk4::Label::new(Some(text("Assistant", "Ассистент")))),
    );
    notebook.append_page(
        &scrolled_tab(&agent_preferences(profiles, save)),
        Some(&gtk4::Label::new(Some(text("Agent", "Агент")))),
    );
    notebook.upcast()
}

fn scrolled_tab(child: &impl IsA<gtk4::Widget>) -> gtk4::ScrolledWindow {
    let widget = child.as_ref();
    widget.set_margin_bottom(12);
    let scroller = gtk4::ScrolledWindow::new();
    scroller.set_child(Some(widget));
    scroller.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Automatic);
    scroller.set_propagate_natural_height(false);
    scroller.set_min_content_height(240);
    scroller.set_hexpand(true);
    scroller.set_vexpand(true);
    scroller
}

/// A multi-line list editor: one item per line, saved when the field loses focus.
fn list_editor(
    items: &[String],
    on_commit: impl Fn(Vec<String>) + Clone + 'static,
) -> gtk4::ScrolledWindow {
    let view = gtk4::TextView::new();
    view.set_wrap_mode(gtk4::WrapMode::WordChar);
    view.buffer().set_text(&items.join("\n"));
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&view)
        .min_content_height(64)
        .max_content_height(96)
        .propagate_natural_height(true)
        .hexpand(true)
        .build();
    scroll.add_css_class("ai-settings-editor");
    let buffer = view.buffer().downgrade();
    let commit: Rc<dyn Fn()> = Rc::new(move || {
        let Some(buffer) = buffer.upgrade() else {
            return;
        };
        let value = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string();
        on_commit(
            value
                .lines()
                .map(|line| line.trim().to_string())
                .filter(|line| !line.is_empty())
                .collect(),
        );
    });
    let focus = gtk4::EventControllerFocus::new();
    let leave = Rc::clone(&commit);
    focus.connect_leave(move |_| leave());
    view.add_controller(focus);
    view.connect_unmap(move |_| commit());
    scroll
}

fn agent_preferences(profiles: &Rc<RefCell<Profiles>>, save: &Rc<dyn Fn()>) -> gtk4::Widget {
    use korterm_ai::profiles::{SearchBackend, SearchSource};
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    let note = gtk4::Label::new(Some(text(
        "Both tools are off by default. The same two switches sit on the chat panel. \
         Search results and command output are untrusted data for the model.",
        "Оба инструмента выключены по умолчанию. Те же два переключателя есть на панели чата. \
         Результаты поиска и вывод команд считаются недоверенными данными для модели.",
    )));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.set_width_chars(1);
    note.set_max_width_chars(56);
    note.add_css_class("dim-label");
    note.set_margin_top(12);
    note.set_margin_start(12);
    note.set_margin_end(12);
    column.append(&note);

    let heading = |label: &str| {
        let heading = gtk4::Label::new(Some(label));
        heading.set_xalign(0.0);
        heading.add_css_class("heading");
        heading.set_margin_top(12);
        heading.set_margin_start(12);
        heading
    };
    let spin = |value: u32, range: &std::ops::RangeInclusive<u32>| {
        let spin =
            gtk4::SpinButton::with_range(f64::from(*range.start()), f64::from(*range.end()), 1.0);
        spin.set_value(f64::from(value));
        spin
    };

    // General
    let general = grid();
    let max_steps = spin(
        profiles.borrow().agent.max_steps,
        &profiles::MAX_STEPS_RANGE,
    );
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        max_steps.connect_value_changed(move |spin| {
            profiles.borrow_mut().agent.max_steps = spin.value() as u32;
            save();
        });
    }
    row(
        &general,
        0,
        text(
            "Most tool rounds per answer",
            "Предел раундов инструментов на ответ",
        ),
        &max_steps,
    );
    column.append(&general);

    // Web search
    column.append(&heading(text("Web search", "Веб-поиск")));
    let source_hint = gtk4::Label::new(None);
    source_hint.set_xalign(0.0);
    source_hint.set_wrap(true);
    source_hint.set_width_chars(1);
    source_hint.set_max_width_chars(56);
    source_hint.add_css_class("dim-label");
    source_hint.set_margin_start(12);
    source_hint.set_margin_end(12);
    column.append(&source_hint);
    let web = grid();
    let web_enabled = gtk4::Switch::new();
    web_enabled.set_halign(gtk4::Align::Start);
    web_enabled.set_valign(gtk4::Align::Center);
    web_enabled.set_active(profiles.borrow().agent.web_search.enabled);
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        web_enabled.connect_active_notify(move |switch| {
            profiles.borrow_mut().agent.web_search.enabled = switch.is_active();
            AGENT_FLAGS_CHANGED.with(|changed| changed.set(true));
            save();
        });
    }
    let web_label = text("Enabled", "Включено");
    web_enabled.update_property(&[gtk4::accessible::Property::Label(web_label)]);
    row(&web, 0, web_label, &web_enabled);

    let source = gtk4::DropDown::from_strings(&[
        text("Search API (your own)", "Поисковый API (свой)"),
        text(
            "Provider search (hosted by the AI provider)",
            "Поиск провайдера (на стороне провайдера AI)",
        ),
        text("Both", "Оба"),
    ]);
    source.set_selected(match profiles.borrow().agent.web_search.source {
        SearchSource::Api => 0,
        SearchSource::Provider => 1,
        SearchSource::Both => 2,
    });
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        source.connect_selected_notify(move |dropdown| {
            profiles.borrow_mut().agent.web_search.source = match dropdown.selected() {
                1 => SearchSource::Provider,
                2 => SearchSource::Both,
                _ => SearchSource::Api,
            };
            save();
        });
    }
    row(&web, 1, text("Source", "Источник"), &source);

    let backend = gtk4::DropDown::from_strings(&["SearXNG", "Brave", "Tavily"]);
    backend.set_selected(match profiles.borrow().agent.web_search.backend {
        SearchBackend::Searxng => 0,
        SearchBackend::Brave => 1,
        SearchBackend::Tavily => 2,
    });
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        backend.connect_selected_notify(move |dropdown| {
            profiles.borrow_mut().agent.web_search.backend = match dropdown.selected() {
                1 => SearchBackend::Brave,
                2 => SearchBackend::Tavily,
                _ => SearchBackend::Searxng,
            };
            save();
        });
    }
    row(&web, 2, text("Search API", "Поисковый API"), &backend);

    let endpoint = profile_entry(&profiles.borrow().agent.web_search.endpoint.clone(), {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        move |value| {
            let value = value.trim().to_string();
            if profiles.borrow().agent.web_search.endpoint != value {
                profiles.borrow_mut().agent.web_search.endpoint = value;
                save();
            }
        }
    });
    endpoint.set_placeholder_text(Some(text(
        "Empty: the default of the API (SearXNG: set the address)",
        "Пусто: адрес API по умолчанию (для SearXNG укажите адрес)",
    )));
    row(&web, 3, text("API address", "Адрес API"), &endpoint);

    let key_field = gtk4::PasswordEntry::new();
    key_field.set_show_peek_icon(true);
    key_field.set_hexpand(true);
    let key_save = gtk4::Button::with_label(text("Save", "Сохранить"));
    let key_forget = gtk4::Button::with_label(text("Forget", "Забыть"));
    let key_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    key_row.append(&key_field);
    key_row.append(&key_save);
    key_row.append(&key_forget);
    row(
        &web,
        4,
        text("Search API key", "Ключ поискового API"),
        &key_row,
    );
    {
        // The three search API fields matter only when Korterm searches itself. The hint says
        // what each source does and warns when provider search cannot work for the profile.
        let profiles = Rc::clone(profiles);
        // Weak: the closure is stored in `source`, so a strong reference would form a cycle.
        let source_in = source.downgrade();
        let source_hint = source_hint.clone();
        let backend = backend.clone();
        let endpoint = endpoint.clone();
        let key_row = key_row.clone();
        let update = move || {
            let Some(source_in) = source_in.upgrade() else {
                return;
            };
            let own = source_in.selected() != 1;
            backend.set_sensitive(own);
            endpoint.set_sensitive(own);
            key_row.set_sensitive(own);
            let mut hint = match source_in.selected() {
                1 => text(
                    "Provider search uses the adapter chosen in the profile (Search adapter): OpenAI Responses, OpenAI Chat, Anthropic, Gemini, OpenRouter or AnyModel. Auto works only for known hosts; any other endpoint needs an explicit adapter. No automatic fallback.",
                    "Поиск провайдера использует адаптер из профиля (Адаптер поиска): OpenAI Responses, OpenAI Chat, Anthropic, Gemini, OpenRouter или AnyModel. Auto работает только для известных хостов; для другого адреса укажите адаптер явно. Автоматической замены нет.",
                ),
                2 => text(
                    "Both: the model can use the search API and the provider search.",
                    "Оба: модель может использовать поисковый API и поиск провайдера.",
                ),
                _ => text(
                    "Search API: KorTerm searches through SearXNG, Brave or Tavily. Requires function tools. Uses the profile's SSH tunnel, including DNS, without direct fallback.",
                    "Поисковый API: KorTerm ищет через SearXNG, Brave или Tavily. Нужны function tools. Запросы и DNS используют SSH профиля, без прямого подключения при ошибке.",
                ),
            }
            .to_string();
            if source_in.selected() != 0 {
                let profiles = profiles.borrow();
                let supported = profiles.active().is_some_and(|profile| {
                    korterm_ai::agent::profile_supports_provider_search(profile, &profile.endpoint)
                });
                if !supported {
                    hint.push('\n');
                    hint.push_str(text(
                        "⚠ Provider search adapter not configured for the active profile. Set Search adapter in the profile or use Search API.",
                        "⚠ Адаптер поиска провайдера не настроен для активного профиля. Укажите Search adapter в профиле или используйте поисковый API.",
                    ));
                }
                if profiles
                    .active()
                    .is_some_and(|profile| korterm_ai::agent::is_anymodel(&profile.endpoint))
                {
                    hint.push('\n');
                    hint.push_str(text(
                        "⚠ AnyModel provider search ignores domain filters and the result limit. In Both mode, these settings apply only to Search API.",
                        "⚠ Поиск провайдера AnyModel не применяет фильтры доменов и лимит результатов. В режиме «Оба» эти настройки действуют только для поискового API.",
                    ));
                }
            }
            source_hint.set_label(&hint);
        };
        update();
        source.connect_selected_notify(move |_| update());
    }
    let key_outcome = gtk4::Label::new(None);
    key_outcome.set_xalign(0.0);
    key_outcome.set_wrap(true);
    key_outcome.set_width_chars(1);
    key_outcome.add_css_class("dim-label");
    web.attach(&key_outcome, 1, 5, 1, 1);
    {
        let key_field = key_field.clone();
        let key_outcome = key_outcome.clone();
        let profiles = Rc::clone(profiles);
        key_save.connect_clicked(move |_| {
            let key = zeroize::Zeroizing::new(String::from(key_field.text().as_str()));
            if key.trim().is_empty() {
                return;
            }
            key_field.set_text("");
            let (backend, endpoint) = {
                let profiles = profiles.borrow();
                let search = &profiles.agent.web_search;
                (search.backend.id(), search.effective_endpoint())
            };
            let memory_id = crate::keyring::search_credential_id(backend, &endpoint);
            let key_outcome = key_outcome.clone();
            glib::spawn_future_local(async move {
                let message = match crate::keyring::store_search_api_key(backend, &endpoint, &key).await {
                    Ok(()) => {
                        crate::ai_panel::memory_keys()
                            .borrow_mut()
                            .remove(&memory_id);
                        text("The key is in Secret Service.", "Ключ сохранён в Secret Service.")
                            .to_string()
                    }
                    Err(err) if err.is_unavailable() => {
                        crate::ai_panel::memory_keys()
                            .borrow_mut()
                            .insert(memory_id, zeroize::Zeroizing::new(key.to_string()));
                        text(
                            "Secret Service is unavailable; the key is kept in memory until KorTerm closes.",
                            "Secret Service недоступен; ключ хранится в памяти до закрытия KorTerm.",
                        )
                        .to_string()
                    }
                    Err(err) => format!(
                        "{}: {err}",
                        text("The key was not stored", "Ключ не сохранён")
                    ),
                };
                key_outcome.set_label(&message);
            });
        });
    }
    {
        let key_outcome = key_outcome.clone();
        let profiles = Rc::clone(profiles);
        key_forget.connect_clicked(move |_| {
            let (backend, endpoint) = {
                let profiles = profiles.borrow();
                let search = &profiles.agent.web_search;
                (search.backend.id(), search.effective_endpoint())
            };
            crate::ai_panel::memory_keys()
                .borrow_mut()
                .remove(&crate::keyring::search_credential_id(backend, &endpoint));
            let key_outcome = key_outcome.clone();
            glib::spawn_future_local(async move {
                if let Err(err) = crate::keyring::remove_search_api_key(backend, &endpoint).await {
                    if !err.is_unavailable() {
                        key_outcome.set_label(&format!(
                            "{}: {err}",
                            text("The key was not removed", "Ключ не удалён")
                        ));
                        return;
                    }
                }
                key_outcome.set_label(text("The key is forgotten.", "Ключ забыт."));
            });
        });
    }

    let max_results = spin(
        profiles.borrow().agent.web_search.max_results,
        &profiles::SEARCH_RESULTS_RANGE,
    );
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        max_results.connect_value_changed(move |spin| {
            profiles.borrow_mut().agent.web_search.max_results = spin.value() as u32;
            save();
        });
    }
    row(
        &web,
        6,
        text("Results per search", "Результатов на поиск"),
        &max_results,
    );

    let allowed = list_editor(
        &profiles.borrow().agent.web_search.allowed_domains.clone(),
        {
            let profiles = Rc::clone(profiles);
            let save = Rc::clone(save);
            move |list| {
                if profiles.borrow().agent.web_search.allowed_domains != list {
                    profiles.borrow_mut().agent.web_search.allowed_domains = list;
                    save();
                }
            }
        },
    );
    crate::chrome::set_tooltip(
        &allowed,
        text(
            "One domain per line. When the list is not empty, only these domains and their subdomains are used.",
            "Один домен на строку. Если список не пуст, используются только эти домены и их поддомены.",
        ),
    );
    row(
        &web,
        7,
        text("Allowed domains", "Разрешённые домены"),
        &allowed,
    );
    let blocked = list_editor(
        &profiles.borrow().agent.web_search.blocked_domains.clone(),
        {
            let profiles = Rc::clone(profiles);
            let save = Rc::clone(save);
            move |list| {
                if profiles.borrow().agent.web_search.blocked_domains != list {
                    profiles.borrow_mut().agent.web_search.blocked_domains = list;
                    save();
                }
            }
        },
    );
    crate::chrome::set_tooltip(
        &blocked,
        text(
            "One domain per line. Results from these domains and their subdomains are dropped.",
            "Один домен на строку. Результаты с этих доменов и их поддоменов отбрасываются.",
        ),
    );
    row(
        &web,
        8,
        text("Blocked domains", "Запрещённые домены"),
        &blocked,
    );
    let fetch_enabled = gtk4::Switch::new();
    fetch_enabled.set_widget_name("ai-web-fetch-enabled");
    fetch_enabled.set_halign(gtk4::Align::Start);
    fetch_enabled.set_valign(gtk4::Align::Center);
    fetch_enabled.set_active(profiles.borrow().agent.web_fetch);
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        fetch_enabled.connect_active_notify(move |switch| {
            profiles.borrow_mut().agent.web_fetch = switch.is_active();
            FETCH_FLAG_CHANGED.with(|changed| changed.set(true));
            save();
        });
    }
    let fetch_label = text(
        "Read public pages (web_fetch)",
        "Читать публичные страницы (web_fetch)",
    );
    fetch_enabled.update_property(&[gtk4::accessible::Property::Label(fetch_label)]);
    row(&web, 9, fetch_label, &fetch_enabled);
    let fetch_hint = gtk4::Label::new(Some(text(
        "Additional permission, off by default; requires Web search to be on. Reads HTML/text without JavaScript or cookies. Domain filters also apply to pages. Attachments disable both search and page reading. With SSH, DNS runs on the SSH host (requires getent); failures never use a direct connection.",
        "Дополнительное разрешение, по умолчанию выключено; требует включённого веб-поиска. Читает HTML/текст без JavaScript и cookies. Фильтры доменов действуют и для страниц. Вложения отключают поиск и чтение страниц. При SSH DNS выполняется на SSH-хосте (нужен getent); прямого подключения при ошибке нет.",
    )));
    fetch_hint.set_xalign(0.0);
    fetch_hint.set_wrap(true);
    fetch_hint.set_width_chars(1);
    fetch_hint.add_css_class("dim-label");
    web.attach(&fetch_hint, 0, 10, 2, 1);
    {
        let profiles = Rc::clone(profiles);
        let source_in = source.downgrade();
        let update = move || {
            let Some(source_in) = source_in.upgrade() else {
                return;
            };
            let anymodel = profiles
                .borrow()
                .active()
                .is_some_and(|profile| korterm_ai::agent::is_anymodel(&profile.endpoint));
            let sensitive = source_in.selected() != 1 || !anymodel;
            max_results.set_sensitive(sensitive);
            // Page reading uses these filters independently of the search source.
            let page_filters = sensitive || profiles.borrow().agent.web_fetch;
            allowed.set_sensitive(page_filters);
            blocked.set_sensitive(page_filters);
        };
        update();
        let update_source = update.clone();
        source.connect_selected_notify(move |_| update_source());
        fetch_enabled.connect_active_notify(move |_| update());
    }
    column.append(&web);

    column.append(&heading(text("Content limits", "Лимиты контента")));
    let limits = grid();
    let capture = spin(
        profiles.borrow().content_limits.episode_capture_kb,
        &profiles::COMMAND_CAPTURE_KB_RANGE,
    );
    capture.set_widget_name("ai-episode-capture-limit");
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        capture.connect_value_changed(move |spin| {
            profiles.borrow_mut().content_limits.episode_capture_kb = spin.value() as u32;
            save();
        });
    }
    row(
        &limits,
        0,
        text("Episode capture (KiB)", "Захват эпизода (КиБ)"),
        &capture,
    );
    let attachment = spin(
        profiles.borrow().content_limits.attachment_chars,
        &profiles::CONTENT_CHARS_RANGE,
    );
    attachment.set_widget_name("ai-attachment-limit");
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        attachment.connect_value_changed(move |spin| {
            profiles.borrow_mut().content_limits.attachment_chars = spin.value() as u32;
            save();
        });
    }
    row(
        &limits,
        1,
        text("Attachment (characters)", "Вложение (символов)"),
        &attachment,
    );
    let duration = spin(
        profiles.borrow().content_limits.episode_capture_minutes,
        &profiles::EPISODE_CAPTURE_MINUTES_RANGE,
    );
    duration.set_widget_name("ai-episode-capture-minutes");
    crate::chrome::set_tooltip(
        &duration,
        text(
            "Stop recording automatically after this many minutes (1–1440). Applies to the next episode. The size limit still applies.",
            "Автоматическая остановка через указанное число минут (1–1440). Применяется к следующему эпизоду. Лимит размера сохраняется.",
        ),
    );
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        duration.connect_value_changed(move |spin| {
            profiles.borrow_mut().content_limits.episode_capture_minutes = spin.value() as u32;
            save();
        });
    }
    row(
        &limits,
        2,
        text(
            "Stop recording after (minutes)",
            "Остановка записи через (минут)",
        ),
        &duration,
    );
    column.append(&limits);
    // Each tab owns one ScrolledWindow in `form()`. Avoid nesting a second vertical
    // scroller here so wheel input reaches the final controls cleanly.
    column.upcast()
}

fn assistant_preferences(profiles: &Rc<RefCell<Profiles>>, save: &Rc<dyn Fn()>) -> gtk4::Widget {
    use korterm_ai::profiles::ResponseLanguage;
    thread_local! {
        static EDITOR_STYLE: std::cell::OnceCell<()> = const { std::cell::OnceCell::new() };
    }
    EDITOR_STYLE.with(|installed| {
        installed.get_or_init(|| {
            let provider = gtk4::CssProvider::new();
            provider.load_from_data(
                ".ai-settings-editor { border: 1px solid alpha(currentColor, 0.45); border-radius: 6px; }",
            );
            gtk4::style_context_add_provider_for_display(
                &gtk4::gdk::Display::default().expect("GTK display"),
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        });
    });
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    let language = gtk4::DropDown::from_strings(&[
        text("Terminal language", "Язык терминала"),
        "English",
        "Русский",
    ]);
    language.set_selected(match profiles.borrow().response_language {
        ResponseLanguage::Terminal => 0,
        ResponseLanguage::En => 1,
        ResponseLanguage::Ru => 2,
    });
    column.append(&gtk4::Label::new(Some(text(
        "Response language",
        "Язык ответов",
    ))));
    column.append(&language);
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        language.connect_selected_notify(move |language| {
            profiles.borrow_mut().response_language = match language.selected() {
                1 => ResponseLanguage::En,
                2 => ResponseLanguage::Ru,
                _ => ResponseLanguage::Terminal,
            };
            save();
        });
    }
    let label = gtk4::Label::new(Some(text(
        "Additional system instructions (empty uses built-in instructions)",
        "Дополнительные системные инструкции (пустое поле оставляет встроенные)",
    )));
    label.set_wrap(true);
    column.append(&label);
    let instructions = gtk4::TextView::new();
    instructions.set_wrap_mode(gtk4::WrapMode::WordChar);
    instructions
        .buffer()
        .set_text(&profiles.borrow().additional_instructions);
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&instructions)
        .min_content_height(96)
        .max_content_height(120)
        .propagate_natural_height(true)
        .vexpand(false)
        .build();
    scroll.add_css_class("ai-settings-editor");
    scroll.set_margin_start(12);
    scroll.set_margin_end(12);
    column.append(&scroll);
    {
        let profiles = Rc::clone(profiles);
        let save = Rc::clone(save);
        let buffer = instructions.buffer().downgrade();
        let commit: Rc<dyn Fn()> = Rc::new(move || {
            let Some(buffer) = buffer.upgrade() else {
                return;
            };
            let value = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            if profiles.borrow().additional_instructions != value {
                profiles.borrow_mut().additional_instructions = value;
                save();
            }
        });
        let focus = gtk4::EventControllerFocus::new();
        let leave = Rc::clone(&commit);
        focus.connect_leave(move |_| leave());
        instructions.add_controller(focus);
        instructions.connect_unmap(move |_| commit());
    }
    column.upcast()
}

/// Editable selection prompts. The context menu reloads this file every time it opens.
fn prompt_library() -> gtk4::Widget {
    let section = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    section.add_css_class("ai-prompt-library");
    section.set_margin_top(16);
    section.set_margin_start(12);
    section.set_margin_end(12);
    let heading = gtk4::Label::new(Some(text("Selection prompts", "Промпты выделения")));
    heading.set_xalign(0.0);
    heading.add_css_class("heading");
    section.append(&heading);
    let note = gtk4::Label::new(Some(text(
        "Up to three prompts appear directly in the terminal menu; four or more use one submenu.",
        "До трёх промптов показываются прямо в меню терминала; четыре и больше — в подменю.",
    )));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.add_css_class("dim-label");
    section.append(&note);

    let path = crate::settings::config_dir().map(|dir| korterm_ai::prompts::default_path(&dir));
    let library = Rc::new(RefCell::new(
        path.as_ref()
            .and_then(|path| {
                korterm_ai::prompts::Library::load(path, crate::i18n::is_russian()).ok()
            })
            .unwrap_or_else(|| korterm_ai::prompts::Library::defaults(crate::i18n::is_russian())),
    ));
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    section.append(&body);

    let save: Rc<dyn Fn()> = {
        let library = Rc::clone(&library);
        let path = path.clone();
        Rc::new(move || {
            if let Some(path) = &path {
                if let Err(err) = library.borrow().save(path) {
                    eprintln!("korterm: cannot save AI prompts: {err}");
                }
            }
        })
    };
    let rebuild_slot: RebuildSlot = Rc::new(RefCell::new(None));
    let rebuild: Rc<dyn Fn()> = {
        let body = body.downgrade();
        let library = Rc::clone(&library);
        let save = Rc::clone(&save);
        let rebuild_slot = Rc::downgrade(&rebuild_slot);
        Rc::new(move || {
            let Some(body) = body.upgrade() else {
                return;
            };
            let root = body.root();
            let restore_focus = root
                .as_ref()
                .is_some_and(|root| root.focus().is_some_and(|focus| focus.is_ancestor(&body)));
            if restore_focus {
                root.as_ref().unwrap().set_focus(None::<&gtk4::Widget>);
            }
            let was_sensitive = body.is_sensitive();
            body.set_sensitive(false);
            while let Some(child) = body.first_child() {
                body.remove(&child);
            }
            for (index, prompt) in library.borrow().prompts.clone().into_iter().enumerate() {
                let card = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
                card.add_css_class("card");
                card.add_css_class("ai-prompt-card");
                card.set_margin_bottom(4);
                let title = gtk4::Entry::new();
                title.add_css_class("ai-prompt-title");
                title.set_text(&prompt.title);
                title.set_placeholder_text(Some(text("Menu title", "Название в меню")));
                {
                    let library = Rc::clone(&library);
                    let save = Rc::clone(&save);
                    title.connect_changed(move |entry| {
                        let changed = {
                            let mut library = library.borrow_mut();
                            library.prompts.get_mut(index).map(|prompt| {
                                prompt.title = entry.text().trim().to_string();
                            })
                        };
                        if changed.is_some() {
                            save();
                        }
                    });
                }
                card.append(&title);

                let prompt_text = gtk4::TextView::new();
                prompt_text.add_css_class("ai-prompt-editor");
                prompt_text.set_wrap_mode(gtk4::WrapMode::WordChar);
                prompt_text.buffer().set_text(&prompt.text);
                let prompt_scroll = gtk4::ScrolledWindow::builder()
                    .child(&prompt_text)
                    .hscrollbar_policy(gtk4::PolicyType::Never)
                    .min_content_height(72)
                    .max_content_height(120)
                    .propagate_natural_height(true)
                    .has_frame(true)
                    .build();
                {
                    let library = Rc::clone(&library);
                    let save = Rc::clone(&save);
                    prompt_text.buffer().connect_changed(move |buffer| {
                        let changed = {
                            let mut library = library.borrow_mut();
                            library.prompts.get_mut(index).map(|prompt| {
                                prompt.text = buffer_text(buffer).trim().to_string();
                            })
                        };
                        if changed.is_some() {
                            save();
                        }
                    });
                }
                card.append(&prompt_scroll);

                let tools = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
                tools.add_css_class("ai-prompt-actions");
                let up = gtk4::Button::with_label("↑");
                crate::chrome::set_tooltip(&up, text("Move prompt up", "Переместить промпт выше"));
                up.set_sensitive(index > 0);
                let down = gtk4::Button::with_label("↓");
                crate::chrome::set_tooltip(
                    &down,
                    text("Move prompt down", "Переместить промпт ниже"),
                );
                down.set_sensitive(index + 1 < library.borrow().prompts.len());
                let remove = gtk4::Button::with_label(text("Delete", "Удалить"));
                remove.add_css_class("destructive-action");
                crate::chrome::set_tooltip(
                    &remove,
                    text(
                        "Delete this selection prompt",
                        "Удалить этот промпт выделения",
                    ),
                );
                tools.append(&up);
                tools.append(&down);
                tools.append(&remove);
                card.append(&tools);

                for (button, target) in [(up, index.saturating_sub(1)), (down, index + 1)] {
                    let library = Rc::clone(&library);
                    let save = Rc::clone(&save);
                    let rebuild_slot = rebuild_slot.clone();
                    button.connect_clicked(move |_| {
                        if target < library.borrow().prompts.len() {
                            library.borrow_mut().prompts.swap(index, target);
                            save();
                            invoke_rebuild(&rebuild_slot);
                        }
                    });
                }
                {
                    let library = Rc::clone(&library);
                    let save = Rc::clone(&save);
                    let rebuild_slot = rebuild_slot.clone();
                    let dialog_parent = tools.downgrade();
                    let title_entry = title.clone();
                    let prompt_id = prompt.id.clone();
                    remove.connect_clicked(move |_| {
                        let prompt_title = prompt_dialog_title(&title_entry.text());
                        let message = if crate::i18n::is_russian() {
                            format!("Удалить промпт «{prompt_title}»?")
                        } else {
                            format!("Delete the prompt “{prompt_title}”?")
                        };
                        let Some(parent) = dialog_parent
                            .upgrade()
                            .and_then(|widget| widget.root())
                            .and_then(|root| root.downcast::<gtk4::Window>().ok())
                        else {
                            return;
                        };
                        let library = Rc::clone(&library);
                        let save = Rc::clone(&save);
                        let rebuild_slot = rebuild_slot.clone();
                        let prompt_id = prompt_id.clone();
                        crate::modal::confirm(
                            Some(&parent),
                            &message,
                            text(
                                "This selection prompt will be removed and cannot be restored.",
                                "Этот промпт выделения будет удалён без возможности восстановления.",
                            ),
                            text("Cancel", "Отмена"),
                            text("Delete", "Удалить"),
                            crate::modal::ConfirmStyle::Destructive,
                            move |accepted| {
                                if accepted {
                                    let position = library
                                        .borrow()
                                        .prompts
                                        .iter()
                                        .position(|prompt| prompt.id == prompt_id);
                                    if let Some(position) = position {
                                        library.borrow_mut().prompts.remove(position);
                                        save();
                                        invoke_rebuild(&rebuild_slot);
                                    }
                                }
                            },
                        );
                    });
                }
                body.append(&card);
            }

            let add = gtk4::Button::with_label(text("Add prompt", "Добавить промпт"));
            add.set_halign(gtk4::Align::Start);
            add.set_sensitive(library.borrow().prompts.len() < korterm_ai::prompts::MAX_PROMPTS);
            let library = Rc::clone(&library);
            let save = Rc::clone(&save);
            let rebuild_slot = rebuild_slot.clone();
            add.connect_clicked(move |_| {
                library.borrow_mut().add();
                save();
                invoke_rebuild(&rebuild_slot);
            });
            body.append(&add);
            body.set_sensitive(was_sensitive);
            if restore_focus {
                body.child_focus(gtk4::DirectionType::TabForward);
            }
        })
    };
    *rebuild_slot.borrow_mut() = Some(Rc::clone(&rebuild));
    rebuild();
    own_rebuild(&section, rebuild_slot);
    section.upcast()
}

fn buffer_text(buffer: &gtk4::TextBuffer) -> String {
    buffer
        .text(&buffer.start_iter(), &buffer.end_iter(), true)
        .to_string()
}

fn prompt_dialog_title(title: &str) -> String {
    let title = title
        .chars()
        .filter_map(|character| {
            if is_invisible_format_character(character) {
                None
            } else if character.is_control() {
                Some(' ')
            } else {
                Some(character)
            }
        })
        .take(80)
        .collect::<String>();
    let title = title.trim();
    if title.is_empty() {
        text("Untitled prompt", "Промпт без названия").to_string()
    } else {
        title.to_string()
    }
}

fn is_invisible_format_character(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}'
            | '\u{e0100}'..='\u{e01ef}'
    )
}

/// Blocking connection check used only from a worker thread. The tunnel lives for the complete
/// HTTP request and is then closed.
fn check_profile_connection(
    profile: &Profile,
    api_key: Option<&str>,
    config_dir: Option<std::path::PathBuf>,
    cancel: &korterm_ai::providers::Cancel,
) -> Result<(), String> {
    if cancel.is_stopped() {
        return Err("connection check cancelled".into());
    }
    let Some(host_name) = &profile.ssh_proxy else {
        return korterm_ai::providers::check_connection_cancellable_with_tls(
            &profile.endpoint,
            api_key,
            None,
            profile.ignore_tls_verify,
            cancel,
        );
    };
    let config_dir = config_dir.ok_or_else(|| {
        text(
            "The configuration directory is unavailable.",
            "Каталог конфигурации недоступен.",
        )
        .to_string()
    })?;
    let home = std::env::var_os("HOME").ok_or_else(|| "HOME is unavailable".to_string())?;
    let paths = korterm_ssh::store::Paths::new(&config_dir, &std::path::PathBuf::from(home));
    let inventory = korterm_ssh::store::Inventory::load(&paths).map_err(|err| {
        format!(
            "{}: {err}",
            text("Could not read SSH hosts", "Не удалось прочитать SSH-узлы")
        )
    })?;
    let host = inventory
        .find(host_name)
        .map(|entry| &entry.host)
        .ok_or_else(|| {
            format!(
                "{}: {host_name}",
                text(
                    "The SSH proxy profile was not found",
                    "Профиль SSH-прокси не найден"
                )
            )
        })?;
    let tunnel = korterm_ssh::socks::SocksTunnel::start(host)?;
    if cancel.is_stopped() {
        return Err("connection check cancelled".into());
    }
    korterm_ai::providers::check_connection_cancellable_with_tls(
        &profile.endpoint,
        api_key,
        Some(&tunnel.proxy_url()),
        profile.ignore_tls_verify,
        cancel,
    )
}

fn credential_profile(profiles: &Rc<RefCell<Profiles>>, id: &str) -> Option<Profile> {
    profiles
        .borrow()
        .list()
        .iter()
        .find(|profile| profile.id == id)
        .cloned()
}

/// Applies `change` to the profile `id` of the list.
fn update(profiles: &Rc<RefCell<Profiles>>, id: &str, change: impl FnOnce(&mut Profile)) {
    let mut profiles = profiles.borrow_mut();
    if let Some(profile) = profiles.list_mut().iter_mut().find(|p| p.id == id) {
        change(profile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_content_limit_controls_save_defaults_and_updates() {
        gtk4::init().unwrap();
        fn control(root: &gtk4::Widget, name: &str) -> Option<gtk4::SpinButton> {
            if root.widget_name() == name {
                return root.clone().downcast().ok();
            }
            let mut child = root.first_child();
            while let Some(widget) = child {
                if let Some(found) = control(&widget, name) {
                    return Some(found);
                }
                child = widget.next_sibling();
            }
            None
        }
        let profiles = Rc::new(RefCell::new(Profiles::default()));
        let saves = Rc::new(Cell::new(0));
        let count = saves.clone();
        let save: Rc<dyn Fn()> = Rc::new(move || count.set(count.get() + 1));
        let widget = agent_preferences(&profiles, &save);
        for (name, default, updated) in [
            ("ai-episode-capture-limit", 64, 256),
            ("ai-attachment-limit", 16_000, 80_000),
            ("ai-episode-capture-minutes", 10, 30),
        ] {
            let spin = control(&widget, name).expect(name);
            assert_eq!(spin.value_as_int(), default);
            spin.set_value(f64::from(updated));
        }
        let duration = control(&widget, "ai-episode-capture-minutes").unwrap();
        assert_eq!(duration.adjustment().lower(), 1.0);
        assert_eq!(duration.adjustment().upper(), 1440.0);
        assert_eq!(saves.get(), 3);
        let profiles = profiles.borrow();
        assert_eq!(profiles.content_limits.episode_capture_kb, 256);
        assert_eq!(profiles.content_limits.attachment_chars, 80_000);
        assert_eq!(profiles.content_limits.episode_capture_minutes, 30);
        drop(profiles);
        let window = gtk4::Window::new();
        window.set_title(Some("Korterm capture timeout settings fixture"));
        window.set_default_size(700, 700);
        assert!(widget.is::<gtk4::Box>());
        let scroll = gtk4::ScrolledWindow::builder()
            .child(&widget)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .build();
        window.set_child(Some(&scroll));
        window.present();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < until {
            glib::MainContext::default().iteration(false);
            let adjustment = scroll.vadjustment();
            adjustment.set_value(adjustment.upper() - adjustment.page_size());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        window.close();
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_web_fetch_permission_survives_save_and_reopen() {
        gtk4::init().expect("GTK display");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        Profiles::default().save(&path).unwrap();
        AGENT_FLAGS_CHANGED.with(|changed| changed.set(false));
        for enabled in [true, false] {
            let profiles = Rc::new(RefCell::new(Profiles::load(&path).unwrap()));
            let save = profile_save_callback(&profiles, Some(path.clone()));
            let widget = agent_preferences(&profiles, &save);
            let mut children = Vec::new();
            descendants(&widget, &mut children);
            let fetch = children
                .iter()
                .find(|widget| widget.widget_name() == "ai-web-fetch-enabled")
                .unwrap()
                .downcast_ref::<gtk4::Switch>()
                .unwrap();
            assert_eq!(fetch.is_active(), !enabled);
            profiles.borrow_mut().agent.run_command = true;
            profiles.borrow_mut().agent.web_search.enabled = true;
            fetch.set_active(enabled);
            let stored = Profiles::load(&path).unwrap();
            assert!(!stored.agent.run_command);
            assert!(!stored.agent.web_search.enabled);
            assert_eq!(Profiles::load(&path).unwrap().agent.web_fetch, enabled);
            save();
            assert_eq!(Profiles::load(&path).unwrap().agent.web_fetch, enabled);
        }
        // Unrelated saves must still preserve permissions changed by another panel.
        let profiles = Rc::new(RefCell::new(Profiles::load(&path).unwrap()));
        let save = profile_save_callback(&profiles, Some(path.clone()));
        let mut disk = Profiles::load(&path).unwrap();
        disk.agent.web_fetch = true;
        disk.save(&path).unwrap();
        save();
        assert!(Profiles::load(&path).unwrap().agent.web_fetch);
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_anymodel_provider_search_explains_filter_limits() {
        gtk4::init().expect("GTK display");
        crate::tabler_icons::init();
        let mut settings = Profiles::default();
        let active = settings.active.clone();
        let profile = settings
            .list_mut()
            .iter_mut()
            .find(|p| p.id == active)
            .unwrap();
        profile.endpoint = "https://anymodel.org/v1".into();
        settings.agent.web_search.source = korterm_ai::profiles::SearchSource::Provider;
        let profiles = Rc::new(RefCell::new(settings));
        let save: Rc<dyn Fn()> = Rc::new(|| {});
        let widget = agent_preferences(&profiles, &save);
        let mut children = Vec::new();
        descendants(&widget, &mut children);
        let source = children
            .iter()
            .filter_map(|w| w.downcast_ref::<gtk4::DropDown>())
            .find(|dropdown| {
                dropdown
                    .model()
                    .and_then(|model| model.item(0))
                    .and_then(|item| item.downcast::<gtk4::StringObject>().ok())
                    .is_some_and(|item| {
                        item.string() == text("Search API (your own)", "Поисковый API (свой)")
                    })
            })
            .unwrap();
        let filters: Vec<_> = children
            .iter()
            .filter(|w| {
                w.tooltip_text().is_some_and(|tip| {
                    tip.starts_with(text("One domain per line.", "Один домен на строку."))
                })
            })
            .collect();
        assert_eq!(filters.len(), 2);
        assert!(filters.iter().all(|w| !w.is_sensitive()));
        assert!(children
            .iter()
            .filter_map(|w| w.downcast_ref::<gtk4::Label>())
            .any(|label| label.text().contains(text(
                "AnyModel provider search ignores",
                "Поиск провайдера AnyModel не применяет"
            ))));
        source.set_selected(2);
        assert!(filters.iter().all(|w| w.is_sensitive()));
        source.set_selected(0);
        assert!(filters.iter().all(|w| w.is_sensitive()));
        source.set_selected(1);
        let fetch = children
            .iter()
            .find(|widget| widget.widget_name() == "ai-web-fetch-enabled")
            .unwrap()
            .downcast_ref::<gtk4::Switch>()
            .unwrap();
        assert!(!fetch.is_active());
        fetch.set_active(true);
        assert!(profiles.borrow().agent.web_fetch);
        assert!(filters.iter().all(|w| w.is_sensitive()));
        fetch.set_active(false);
        assert!(!profiles.borrow().agent.web_fetch);
        assert!(filters.iter().all(|w| !w.is_sensitive()));
    }

    fn tab_content(tabs: &gtk4::Notebook, page: u32) -> gtk4::Widget {
        let scroll = tabs
            .nth_page(Some(page))
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .unwrap();
        let viewport = scroll
            .child()
            .unwrap()
            .downcast::<gtk4::Viewport>()
            .unwrap();
        viewport.child().unwrap()
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_settings_tabs_keep_distinct_rows_and_bounded_editors() {
        gtk4::init().expect("GTK display");
        let profiles = Rc::new(RefCell::new(Profiles::default()));
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = {
            let state = Rc::clone(&state);
            Rc::new(move |apply| apply(&mut state.borrow_mut()))
        };
        let save: Rc<dyn Fn()> = Rc::new(|| {});
        let widget = profile_editor(&state, &edit, profiles.clone(), save);
        let tabs = widget
            .first_child()
            .unwrap()
            .first_child()
            .unwrap()
            .downcast::<gtk4::Notebook>()
            .unwrap();
        let window = gtk4::Window::new();
        window.set_title(Some("Korterm assistant settings layout"));
        window.set_default_size(850, 850);
        window.set_child(Some(&widget));
        window.present();
        for page in 0..4 {
            tabs.set_current_page(Some(page));
            let deadline = std::time::Instant::now() + Duration::from_millis(250);
            while std::time::Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
            if page == 1 {
                let privacy = tab_content(&tabs, page);
                let grid = privacy
                    .first_child()
                    .unwrap()
                    .downcast::<gtk4::Grid>()
                    .unwrap();
                assert!(grid.child_at(1, 5).is_some(), "chat input row");
                // The failure hint row was removed; the two command action rows are 6 and 7.
                assert!(grid.child_at(1, 4).is_none());
                assert!(grid.child_at(1, 3).is_none(), "Run setting removed");
                let insert = grid
                    .child_at(1, 6)
                    .and_then(|w| w.downcast::<gtk4::CheckButton>().ok())
                    .expect("command actions insert row");
                let run = grid
                    .child_at(1, 7)
                    .and_then(|w| w.downcast::<gtk4::CheckButton>().ok())
                    .expect("command actions run row");
                assert_eq!(
                    insert.label().as_deref(),
                    Some(text(
                        "Enable Insert in assistant command cards",
                        "Включить Insert в блоках команд ассистента"
                    ))
                );
                assert_eq!(
                    run.label().as_deref(),
                    Some(text(
                        "Enable Run in assistant command cards",
                        "Включить Run в блоках команд ассистента"
                    ))
                );
                let (initial_insert, initial_run) = {
                    let current = profiles.borrow();
                    (current.allow_command_insert, current.allow_command_run)
                };
                assert_eq!(insert.is_active(), initial_insert);
                assert_eq!(run.is_active(), initial_run);
                insert.set_active(!initial_insert);
                assert_eq!(profiles.borrow().allow_command_insert, !initial_insert);
                assert_eq!(profiles.borrow().allow_command_run, initial_run);
                run.set_active(!initial_run);
                assert_eq!(profiles.borrow().allow_command_run, !initial_run);
                insert.set_active(initial_insert);
                run.set_active(initial_run);
                assert_eq!(profiles.borrow().allow_command_insert, initial_insert);
                assert_eq!(profiles.borrow().allow_command_run, initial_run);
            }
            if let Ok(directory) = std::env::var("KORTERM_SETTINGS_SCREENSHOTS") {
                assert!(std::process::Command::new("scrot")
                    .arg(format!("{directory}/tab-{page}.png"))
                    .status()
                    .unwrap()
                    .success());
            }
        }
        window.close();
    }

    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn gtk_profile_switch_keeps_focus_and_scroll_at_top() {
        gtk4::init().expect("GTK display");
        let profiles = Rc::new(RefCell::new(Profiles::default()));
        let mut second = profiles.borrow().list()[0].clone();
        second.id = "scroll-test-second".into();
        second.name = "Second".into();
        profiles.borrow_mut().upsert(second);
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let save: Rc<dyn Fn()> = Rc::new(|| {});
        let editor = profile_editor(&state, &edit, profiles, save);
        let scroll = gtk4::ScrolledWindow::builder()
            .child(&editor)
            .vexpand(true)
            .build();
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        column.append(&scroll);
        column.append(&gtk4::Button::with_label("Close"));
        let window = gtk4::Window::builder()
            .default_width(620)
            .default_height(640)
            .child(&column)
            .build();
        let pump = || {
            let until = std::time::Instant::now() + Duration::from_millis(250);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        window.present();
        pump();
        for index in [1, 0, 1, 0] {
            let tabs = editor
                .first_child()
                .unwrap()
                .first_child()
                .unwrap()
                .downcast::<gtk4::Notebook>()
                .unwrap();
            let page_scroll = tabs
                .nth_page(Some(0))
                .unwrap()
                .downcast::<gtk4::ScrolledWindow>()
                .unwrap();
            let connection = tab_content(&tabs, 0);
            let grid = connection
                .first_child()
                .unwrap()
                .downcast::<gtk4::Grid>()
                .unwrap();
            let picker = grid
                .child_at(1, 0)
                .unwrap()
                .downcast::<gtk4::DropDown>()
                .unwrap();
            assert!(picker.grab_focus());
            page_scroll.vadjustment().set_value(0.0);
            scroll.vadjustment().set_value(0.0);
            pump();
            picker.set_selected(index);
            pump();
            let focus = GtkWindowExt::focus(&window).expect("focus restored");
            assert!(focus.is_ancestor(&editor));
            assert!(
                page_scroll.vadjustment().value() < 1.0 && scroll.vadjustment().value() < 1.0,
                "profile switch scrolled to page={} outer={}",
                page_scroll.vadjustment().value(),
                scroll.vadjustment().value()
            );
        }
        window.destroy();
    }

    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn gtk_repeated_profile_rebuilds_dispose_old_forms_and_prompt_editors() {
        gtk4::init().expect("GTK display");
        let profiles = Rc::new(RefCell::new(Profiles::default()));
        for id in ["first", "second"] {
            profiles.borrow_mut().upsert(Profile {
                id: id.into(),
                name: id.into(),
                provider: ProviderKind::Mock,
                endpoint: String::new(),
                model: String::new(),
                ssh_proxy: None,
                ignore_tls_verify: false,
                search_adapter: korterm_ai::provider_search::SearchAdapter::Auto,
            });
        }
        profiles.borrow_mut().active = "first".into();
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let save: Rc<dyn Fn()> = Rc::new(|| {});
        let widget = profile_editor(&state, &edit, profiles.clone(), save);
        let weak_widget = widget.downgrade();
        let body = widget.first_child().unwrap();
        let weak_body = body.downgrade();
        let context = glib::MainContext::default();
        let tracked = |tabs: &gtk4::Notebook| {
            let prompts = tab_content(tabs, 2);
            let cards = prompts.last_child().unwrap();
            let card = cards.first_child().expect("default prompt card");
            let title = card.first_child().unwrap();
            let scroll = title
                .next_sibling()
                .unwrap()
                .downcast::<gtk4::ScrolledWindow>()
                .unwrap();
            let editor = scroll.child().unwrap();
            let tools = card.last_child().unwrap();
            let connection = tab_content(tabs, 0);
            let grid = connection
                .first_child()
                .unwrap()
                .downcast::<gtk4::Grid>()
                .unwrap();
            let mut widgets = vec![
                tabs.clone().upcast::<gtk4::Widget>(),
                prompts,
                cards,
                card,
                title,
                editor,
                tools,
            ];
            for row in [0, 1, 3, 4, 6, 8] {
                widgets.push(grid.child_at(1, row).unwrap());
            }
            widgets
                .iter()
                .map(|widget| widget.downgrade())
                .collect::<Vec<_>>()
        };
        for id in ["second", "first"].into_iter().cycle().take(12) {
            let old = {
                let tabs = body
                    .first_child()
                    .unwrap()
                    .downcast::<gtk4::Notebook>()
                    .unwrap();
                let old = tracked(&tabs);
                let connection = tab_content(&tabs, 0);
                let grid = connection
                    .first_child()
                    .unwrap()
                    .downcast::<gtk4::Grid>()
                    .unwrap();
                let picker = grid
                    .child_at(1, 0)
                    .unwrap()
                    .downcast::<gtk4::DropDown>()
                    .unwrap();
                let next = profiles
                    .borrow()
                    .list()
                    .iter()
                    .position(|p| p.id == id)
                    .unwrap();
                picker.set_selected(next as u32);
                assert_eq!(profiles.borrow().active, id);
                let current = body.first_child().unwrap();
                assert_ne!(
                    current,
                    tabs.clone().upcast::<gtk4::Widget>(),
                    "profile switch must really rebuild"
                );
                old
            };
            while context.pending() {
                context.iteration(false);
            }
            for (index, weak) in old.iter().enumerate() {
                assert!(
                    weak.upgrade().is_none(),
                    "old profile retained widget {index}: {:?}",
                    weak.upgrade().map(|widget| widget.type_())
                );
            }
        }
        let final_widgets = {
            let tabs = body
                .first_child()
                .unwrap()
                .downcast::<gtk4::Notebook>()
                .unwrap();
            tracked(&tabs)
        };
        let weak_profiles = Rc::downgrade(&profiles);
        drop(profiles);
        drop(body);
        drop(widget);
        while context.pending() {
            context.iteration(false);
        }
        assert!(weak_widget.upgrade().is_none());
        assert!(weak_body.upgrade().is_none());
        assert!(
            weak_profiles.upgrade().is_none(),
            "rebuild slot retained profiles"
        );
        for weak in final_widgets {
            assert!(
                weak.upgrade().is_none(),
                "final prompt library retained a widget"
            );
        }
    }

    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn gtk_provider_and_profile_switching_preserve_offline_values_and_sensitivity() {
        gtk4::init().expect("GTK display");
        let profiles = Rc::new(RefCell::new(Profiles::default()));
        for (id, provider) in [
            ("offline", ProviderKind::Mock),
            ("online", ProviderKind::OpenAi),
        ] {
            profiles.borrow_mut().upsert(Profile {
                id: id.into(),
                name: id.into(),
                provider,
                endpoint: "https://example.invalid/v1".into(),
                model: "saved-model".into(),
                ssh_proxy: None,
                ignore_tls_verify: false,
                search_adapter: korterm_ai::provider_search::SearchAdapter::Auto,
            });
        }
        let selected = Rc::new(Cell::new(0));
        let save: Rc<dyn Fn()> = Rc::new(|| {});
        let rebuilds = Rc::new(Cell::new(0));
        let rebuild: Rc<dyn Fn()> = {
            let rebuilds = rebuilds.clone();
            Rc::new(move || rebuilds.set(rebuilds.get() + 1))
        };
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        for id in ["offline", "online"] {
            selected.set(
                profiles
                    .borrow()
                    .list()
                    .iter()
                    .position(|p| p.id == id)
                    .unwrap(),
            );
            let widget = form(&profiles, &selected, &save, &state, &edit, &rebuild);
            let tabs = widget.downcast::<gtk4::Notebook>().unwrap();
            let connection = tab_content(&tabs, 0);
            let grid = connection
                .first_child()
                .unwrap()
                .downcast::<gtk4::Grid>()
                .unwrap();
            let provider = grid
                .child_at(1, 2)
                .unwrap()
                .downcast::<gtk4::DropDown>()
                .unwrap();
            let endpoint = grid
                .child_at(1, 3)
                .unwrap()
                .downcast::<gtk4::Entry>()
                .unwrap();
            let model = grid
                .child_at(1, 4)
                .unwrap()
                .downcast::<gtk4::Entry>()
                .unwrap();
            let ignore_tls = grid
                .child_at(1, 8)
                .unwrap()
                .downcast::<gtk4::CheckButton>()
                .unwrap();
            assert!(!ignore_tls.is_active());
            for online in [id == "online", id != "online", id == "online"] {
                provider.set_selected(u32::from(online));
                for row in [3, 4, 6, 7, 8] {
                    assert_eq!(grid.child_at(1, row).unwrap().is_sensitive(), online);
                }
                assert_eq!(endpoint.text(), "https://example.invalid/v1");
                assert_eq!(model.text(), "saved-model");
                assert_eq!(
                    credential_profile(&profiles, id).unwrap().provider,
                    if online {
                        ProviderKind::OpenAi
                    } else {
                        ProviderKind::Mock
                    }
                );
            }
            if id == "online" {
                ignore_tls.set_active(true);
                assert!(credential_profile(&profiles, id).unwrap().ignore_tls_verify);
                ignore_tls.set_active(false);
                assert!(!credential_profile(&profiles, id).unwrap().ignore_tls_verify);
            }
            let picker = grid
                .child_at(1, 0)
                .unwrap()
                .downcast::<gtk4::DropDown>()
                .unwrap();
            let next = (selected.get() + 1) % profiles.borrow().list().len();
            picker.set_selected(next as u32);
            assert_eq!(selected.get(), next);
            assert_eq!(profiles.borrow().active, profiles.borrow().list()[next].id);
        }
        assert_eq!(rebuilds.get(), 2);
    }

    fn descendants(widget: &gtk4::Widget, found: &mut Vec<gtk4::Widget>) {
        found.push(widget.clone());
        if let Some(button) = widget.downcast_ref::<gtk4::MenuButton>() {
            if let Some(child) = button.popover().and_then(|popover| popover.child()) {
                descendants(&child, found);
            }
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            descendants(&current, found);
            child = current.next_sibling();
        }
    }

    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn gtk_new_profile_takes_preset_and_name_and_shows_it_at_once() {
        gtk4::init().expect("GTK display");
        let profiles = Rc::new(RefCell::new(Profiles::default()));
        let before = profiles.borrow().list().len();
        let selected = Rc::new(Cell::new(0));
        let save: Rc<dyn Fn()> = Rc::new(|| {});
        let rebuild: Rc<dyn Fn()> = Rc::new(|| {});
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let widget = form(&profiles, &selected, &save, &state, &edit, &rebuild);
        let mut all = Vec::new();
        descendants(&widget, &mut all);

        let menu = all
            .iter()
            .find_map(|w| w.downcast_ref::<gtk4::MenuButton>())
            .expect("add button");
        let popover = menu.popover().expect("popover");
        let mut inside = Vec::new();
        descendants(&popover.child().unwrap(), &mut inside);
        let name = inside
            .iter()
            .find_map(|w| w.downcast_ref::<gtk4::Entry>())
            .expect("name field");
        let preset = inside
            .iter()
            .find_map(|w| w.downcast_ref::<gtk4::DropDown>())
            .expect("preset list");
        let create = inside
            .iter()
            .find(|w| w.has_css_class("suggested-action"))
            .and_then(|w| w.downcast_ref::<gtk4::Button>())
            .expect("create button");

        assert_eq!(name.text(), preset_name(&PRESETS[0]));
        preset.set_selected(2);
        assert_eq!(name.text(), preset_name(&PRESETS[2]));
        name.set_text("Home server");
        create.emit_clicked();

        let list = profiles.borrow();
        assert_eq!(list.list().len(), before + 1);
        let made = list.list().last().unwrap();
        assert_eq!(made.name, "Home server");
        assert_eq!(made.provider, ProviderKind::OpenAi);
        assert_eq!(made.endpoint, "http://localhost:11434/v1");
        assert_eq!(list.active, made.id);
        drop(list);
        assert_eq!(selected.get(), before);
    }

    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn gtk_typed_name_shows_in_the_profile_list_before_it_is_saved() {
        gtk4::init().expect("GTK display");
        let profiles = Rc::new(RefCell::new(Profiles::default()));
        let selected = Rc::new(Cell::new(1));
        let save: Rc<dyn Fn()> = Rc::new(|| {});
        let rebuild: Rc<dyn Fn()> = Rc::new(|| {});
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let widget = form(&profiles, &selected, &save, &state, &edit, &rebuild);
        let mut all = Vec::new();
        descendants(&widget, &mut all);
        let grid = all
            .iter()
            .find_map(|w| w.downcast_ref::<gtk4::Grid>())
            .expect("profile grid");
        let picker = grid
            .child_at(1, 0)
            .unwrap()
            .downcast::<gtk4::DropDown>()
            .unwrap();
        let name = grid
            .child_at(1, 1)
            .unwrap()
            .downcast::<gtk4::Entry>()
            .unwrap();
        name.set_text("Work proxy");
        let model = picker
            .model()
            .unwrap()
            .downcast::<gtk4::StringList>()
            .unwrap();
        assert_eq!(model.string(1).unwrap(), "Work proxy");
        // Typing is not a choice: the selection stays as it was.
        assert_eq!(picker.selected(), 1);
        assert_eq!(selected.get(), 1);
    }
    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn gtk_connection_check_unmap_and_disposal_cancel_without_retaining_button() {
        gtk4::init().expect("GTK display");
        let window = gtk4::Window::new();
        let button = gtk4::Button::new();
        window.set_child(Some(&button));
        let active = connection_check_owner(&button);
        window.present();
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        assert!(button.is_mapped());
        let cancel = korterm_ai::providers::Cancel::default();
        active.borrow_mut().replace(ConnectionCheck(cancel.clone()));
        window.set_visible(false);
        assert!(cancel.is_stopped(), "unmap must cancel immediately");
        let disposed = korterm_ai::providers::Cancel::default();
        active
            .borrow_mut()
            .replace(ConnectionCheck(disposed.clone()));
        drop(active);
        let weak = button.downgrade();
        window.set_child(gtk4::Widget::NONE);
        window.destroy();
        drop(window);
        drop(button);
        while context.pending() {
            context.iteration(false);
        }
        assert!(
            weak.upgrade().is_none(),
            "lifecycle handler retained its widget"
        );
        assert!(
            disposed.is_stopped(),
            "disposal must cancel even without another unmap"
        );
    }

    #[test]
    fn connection_check_teardown_closes_stalled_socket_and_worker() {
        use std::io::Read;
        use std::net::TcpListener;

        for teardown in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let profile = Profile {
                id: "cancel-test".into(),
                name: "Test".into(),
                provider: ProviderKind::OpenAi,
                endpoint: format!("http://{}", listener.local_addr().unwrap()),
                model: "test".into(),
                ssh_proxy: None,
                ignore_tls_verify: false,
                search_adapter: korterm_ai::provider_search::SearchAdapter::Auto,
            };
            let (ready_tx, ready_rx) = mpsc::channel();
            let server = std::thread::spawn(move || {
                listener.set_nonblocking(true).unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "worker did not connect"
                            );
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(err) => panic!("accept: {err}"),
                    }
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    assert_eq!(socket.read(&mut byte).unwrap(), 1);
                    request.push(byte[0]);
                    assert!(request.len() < 8192);
                }
                ready_tx.send(()).unwrap();
                // Never reply: cancellation, not an HTTP response, must close the peer.
                match socket.read(&mut [0]) {
                    Ok(0) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset => {}
                    result => panic!("cancelled connection remained open: {result:?}"),
                }
            });
            let owner = ConnectionCheck(korterm_ai::providers::Cancel::default());
            let cancel = owner.0.clone();
            let worker_cancel = cancel.clone();
            let (done_tx, done_rx) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let result = check_profile_connection(&profile, None, None, &worker_cancel);
                done_tx.send(result).unwrap();
            });
            ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            if teardown {
                // Same owner destruction used by widget unmap/disposal.
                drop(owner);
            } else {
                cancel.stop();
            }
            assert!(cancel.is_stopped());
            let result = done_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("cancelled worker did not exit");
            assert!(result.unwrap_err().contains("cancelled"));
            worker.join().unwrap();
            server.join().unwrap();
        }
    }

    #[test]
    fn connection_checks_do_not_authorize_a_new_destination_with_an_old_key() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        // Loopback only: inspect the actual HTTP Authorization header, without Secret Service.
        let a = TcpListener::bind("127.0.0.1:0").unwrap();
        let b = TcpListener::bind("127.0.0.1:0").unwrap();
        let profile = Profile {
            id: "connection-test".into(),
            name: "Test".into(),
            provider: ProviderKind::OpenAi,
            endpoint: format!("http://{}", a.local_addr().unwrap()),
            model: "test".into(),
            search_adapter: korterm_ai::provider_search::SearchAdapter::Auto,
            ssh_proxy: None,
            ignore_tls_verify: false,
        };
        let profiles = Rc::new(RefCell::new(Profiles::default()));
        profiles.borrow_mut().upsert(profile.clone());
        let snapshot = credential_profile(&profiles, &profile.id).unwrap();
        let keys = crate::ai_panel::memory_keys();
        keys.borrow_mut().insert(
            crate::keyring::ai_credential_id(&snapshot),
            zeroize::Zeroizing::new("destination-a-test-key".into()),
        );
        update(&profiles, &profile.id, |p| {
            p.endpoint = format!("http://{}", b.local_addr().unwrap())
        });
        let changed = credential_profile(&profiles, &profile.id).unwrap();
        assert_eq!(snapshot.id, changed.id);

        for (listener, destination, authorized) in
            [(a, snapshot.clone(), true), (b, changed, false)]
        {
            listener.set_nonblocking(true).unwrap();
            let server = std::thread::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "no connection-check request"
                            );
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(err) => panic!("accept: {err}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    assert_eq!(stream.read(&mut byte).unwrap(), 1);
                    request.push(byte[0]);
                    assert!(request.len() < 8192);
                }
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .unwrap();
                String::from_utf8(request).unwrap().to_ascii_lowercase()
            });
            let key = keys
                .borrow()
                .get(&crate::keyring::ai_credential_id(&destination))
                .map(|key| key.to_string());
            let result = check_profile_connection(
                &destination,
                key.as_deref(),
                None,
                &korterm_ai::providers::Cancel::default(),
            );
            let request = server.join().unwrap();
            result.unwrap();
            assert!(request.starts_with("get /models "));
            assert_eq!(
                request.contains("authorization: bearer destination-a-test-key"),
                authorized
            );
            if !authorized {
                assert!(!request.contains("authorization:"));
            }
        }
        keys.borrow_mut()
            .remove(&crate::keyring::ai_credential_id(&snapshot));
    }

    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn gtk_prompt_library_exposes_themable_card_structure() {
        gtk4::init().expect("GTK display");
        let section = prompt_library();
        assert!(section.has_css_class("ai-prompt-library"));
        let body = section
            .first_child()
            .and_then(|child| child.next_sibling())
            .and_then(|child| child.next_sibling())
            .expect("prompt library body");
        let card = body.first_child().expect("first prompt card");
        assert!(card.has_css_class("ai-prompt-card"));
        let title = card.first_child().expect("prompt title");
        assert!(title.has_css_class("ai-prompt-title"));
        let actions = card.last_child().expect("prompt actions");
        assert!(actions.has_css_class("ai-prompt-actions"));
        let delete = actions.last_child().expect("delete button");
        assert_eq!(
            delete.tooltip_text().as_deref(),
            Some("Delete this selection prompt")
        );
    }

    #[test]
    fn prompt_dialog_title_is_current_bounded_and_single_line() {
        assert_eq!(prompt_dialog_title("New\ntitle"), "New title");
        assert_eq!(prompt_dialog_title("safe\u{202e}txt"), "safetxt");
        assert_eq!(prompt_dialog_title("safe\u{fe0f}txt"), "safetxt");
        assert_eq!(prompt_dialog_title("\n\t"), "Untitled prompt");
        assert_eq!(prompt_dialog_title(&"x".repeat(100)).chars().count(), 80);
    }

    #[test]
    fn connection_check_matches_rejects_tls_verify_and_destination_changes() {
        let profile = Profile {
            id: "lan".into(),
            name: "LAN".into(),
            provider: ProviderKind::OpenAi,
            endpoint: "https://llm.example.com/v1".into(),
            model: "model".into(),
            ssh_proxy: None,
            ignore_tls_verify: false,
            search_adapter: korterm_ai::provider_search::SearchAdapter::Auto,
        };
        let cred = crate::keyring::ai_credential_id(&profile);
        assert!(connection_check_matches(Some(&profile), &cred, false));
        assert!(!connection_check_matches(None, &cred, false));
        assert!(!connection_check_matches(Some(&profile), &cred, true));

        let insecure = Profile {
            ignore_tls_verify: true,
            ..profile.clone()
        };
        assert_eq!(crate::keyring::ai_credential_id(&insecure), cred);
        assert!(!connection_check_matches(Some(&insecure), &cred, false));
        assert!(connection_check_matches(Some(&insecure), &cred, true));

        let moved = Profile {
            endpoint: "https://other.example.com/v1".into(),
            ..profile
        };
        assert!(!connection_check_matches(Some(&moved), &cred, false));
    }
}
