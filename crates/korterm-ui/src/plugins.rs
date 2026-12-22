//! The Plugins page of Preferences: features that can be switched on and off, each with a gear
//! that opens the settings of that plugin alone. A plugin is a built-in module; this list is where
//! it is registered, so the page needs no change when another one is added.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4::glib::WeakRef;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use korterm_record::{LegacyPassword, LegacyPasswordKind, RecordingConfigError};
use zeroize::Zeroizing;

use korterm_quick::{Command, CommandLocation, Commands};

use crate::i18n::{is_russian, text};
use crate::prefs::{entry, grid, row, shortcut_buttons, switch, Edit};
use crate::quick_dialogs::{self, CommandForm};
use crate::settings::Settings;

/// Builds the content of a plugin's settings window. The changes go through `Edit`, as those of
/// the other pages do: they apply at once, and Save in Preferences keeps them.
pub type Configure = fn(&Rc<RefCell<Settings>>, &Edit) -> gtk4::Widget;

/// A switchable feature and the setting that holds its state.
pub struct Plugin {
    pub title: &'static str,
    pub title_ru: &'static str,
    pub description: &'static str,
    pub description_ru: &'static str,
    pub enabled: fn(&Settings) -> bool,
    pub set: fn(&mut Settings, bool),
    /// The plugin's own settings, if it has any; its gear is dimmed when it has none.
    pub configure: Option<Configure>,
    /// Whether the plugin content manages its own scrolling (e.g. per-tab `ScrolledWindow`s).
    pub own_scroll: bool,
}

pub const PLUGINS: &[Plugin] = &[
    Plugin {
        title: "SSH hosts",
        title_ru: "SSH-узлы",
        description: "A side panel with the hosts of ~/.ssh/config, in colour-coded groups. \
                      Double-click a host to connect in a new tab; right-click for more.",
        description_ru: "Боковая панель с узлами из ~/.ssh/config, распределёнными по цветным \
                         группам. Двойной щелчок подключает узел в новой вкладке; правый открывает \
                         дополнительные действия.",
        enabled: |s| s.ssh_manager,
        set: |s, on| s.ssh_manager = on,
        configure: Some(configure_ssh),
        own_scroll: false,
    },
    Plugin {
        title: "Quick commands",
        title_ru: "Быстрые команды",
        description: "A bar of buttons under the terminal, each typing a command or a script \
                      into the focused pane. Right-click the bar to add one.",
        description_ru: "Панель кнопок под терминалом: каждая вводит команду или сценарий в \
                         активную область. Чтобы добавить команду, щёлкните панель правой кнопкой.",
        enabled: |s| s.quick_commands,
        set: |s, on| s.quick_commands = on,
        configure: Some(configure_quick),
        own_scroll: false,
    },
    Plugin {
        title: "Session recording",
        title_ru: "Запись сеансов",
        description: "A record button in the header: records a tab with its panes, a session or \
                      everything, each pane to its own recording.",
        description_ru: "Кнопка записи в заголовке записывает вкладку со всеми её областями, \
                         отдельный сеанс или всё сразу; для каждой области создаётся своя запись.",
        enabled: |s| s.session_recording,
        set: |s, on| s.session_recording = on,
        configure: Some(configure_record),
        own_scroll: false,
    },
    Plugin {
        title: "AI assistant",
        title_ru: "AI-помощник",
        description: "A chat panel beside the terminal. Answers use only the fragments you \
                      attach: the selection or the visible area. Nothing is sent until you ask; \
                      the API key is kept in the system's Secret Service.",
        description_ru: "Панель чата рядом с терминалом. Ответы используют только фрагменты, \
                         которые вы приложили: выделение или видимую область. Ничего не \
                         отправляется без вашего запроса; ключ API хранится в системном Secret \
                         Service.",
        enabled: |s| s.ai_assistant,
        set: |s, on| s.ai_assistant = on,
        configure: Some(crate::ai_settings::configure),
        own_scroll: true,
    },
];

pub fn page(state: &Rc<RefCell<Settings>>, edit: &Edit) -> gtk4::Box {
    let container = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    container.set_margin_top(12);
    container.set_margin_start(12);
    container.set_margin_end(12);

    let list = gtk4::ListBox::new();
    list.set_selection_mode(gtk4::SelectionMode::None);
    for plugin in PLUGINS {
        let labels = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        labels.set_hexpand(true);
        let plugin_title = text(plugin.title, plugin.title_ru);
        let title = gtk4::Label::new(Some(plugin_title));
        title.set_xalign(0.0);
        title.add_css_class("heading");
        let description = gtk4::Label::new(Some(text(plugin.description, plugin.description_ru)));
        description.set_xalign(0.0);
        description.set_wrap(true);
        description.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        // Minimum 1 char lets wrapping notes narrow on compact/zoomed screens while capping
        // comfortable reading measure.
        description.set_width_chars(1);
        description.set_max_width_chars(32);
        description.add_css_class("dim-label");
        labels.append(&title);
        labels.append(&description);

        let toggle = switch((plugin.enabled)(&state.borrow()), {
            let edit = Rc::clone(edit);
            let set = plugin.set;
            move |on: bool| edit(&move |s: &mut Settings| set(s, on))
        });
        toggle.set_valign(gtk4::Align::Center);
        toggle.update_property(&[gtk4::accessible::Property::Label(plugin_title)]);

        let gear = crate::tabler_icons::named_button("korterm-tabler-settings-symbolic");
        gear.add_css_class("flat");
        gear.set_size_request(28, 28);
        gear.set_valign(gtk4::Align::Center);
        let gear_host: gtk4::Widget = match plugin.configure {
            Some(configure) => {
                let tooltip = text("Settings of this plugin", "Настройки этого модуля");
                crate::chrome::set_tooltip(&gear, tooltip);
                gear.update_property(&[gtk4::accessible::Property::Label(tooltip)]);
                let state = Rc::clone(state);
                let edit = Rc::clone(edit);
                let title = plugin_title;
                let own_scroll = plugin.own_scroll;
                gear.connect_clicked(move |button| {
                    let Some(parent) = button.root().and_downcast::<gtk4::Window>() else {
                        return;
                    };
                    if present_plugin_dialog(&parent, title) {
                        return;
                    }
                    let scale = state.borrow().interface_scale;
                    plugin_dialog_for_scale(
                        &parent,
                        title,
                        &configure(&state, &edit),
                        scale,
                        own_scroll,
                    );
                });
                gear.upcast()
            }
            None => {
                let tooltip = text("This plugin has no settings", "У этого модуля нет настроек");
                gear.set_sensitive(false);
                gear.update_property(&[gtk4::accessible::Property::Label(tooltip)]);
                let host = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
                host.set_valign(gtk4::Align::Center);
                crate::chrome::set_tooltip(&host, tooltip);
                host.append(&gear);
                host.upcast()
            }
        };

        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        row.set_margin_top(10);
        row.set_margin_bottom(10);
        row.set_margin_start(12);
        row.set_margin_end(12);
        row.append(&labels);
        row.append(&gear_host);
        row.append(&toggle);
        list.append(&row);
    }
    let frame = gtk4::Frame::new(None);
    frame.set_child(Some(&list));
    container.append(&frame);

    let note = gtk4::Label::new(Some(text(
        "Changes apply and save automatically.",
        "Изменения применяются и сохраняются автоматически.",
    )));
    note.set_xalign(0.0);
    note.add_css_class("dim-label");
    container.append(&note);
    container
}

type PluginDialogEntry = (
    glib::WeakRef<gtk4::Window>,
    String,
    glib::WeakRef<gtk4::Window>,
);

thread_local! {
    static OPEN_PLUGIN_DIALOGS: RefCell<Vec<PluginDialogEntry>> = const { RefCell::new(Vec::new()) };
}

fn find_plugin_dialog(parent: &gtk4::Window, title: &str) -> Option<gtk4::Window> {
    OPEN_PLUGIN_DIALOGS.with_borrow_mut(|dialogs| {
        dialogs.retain(|(p, _, d)| p.upgrade().is_some() && d.upgrade().is_some());
        dialogs
            .iter()
            .find(|(p, t, _)| p.upgrade().as_ref() == Some(parent) && t == title)
            .and_then(|(_, _, d)| d.upgrade())
    })
}

fn present_plugin_dialog(parent: &gtk4::Window, title: &str) -> bool {
    if let Some(existing) = find_plugin_dialog(parent, title) {
        existing.present();
        true
    } else {
        false
    }
}

fn remove_plugin_dialog(window: &gtk4::Window) {
    OPEN_PLUGIN_DIALOGS.with_borrow_mut(|dialogs| {
        dialogs.retain(|(_, _, d)| d.upgrade().is_some_and(|w| w != *window));
    });
}

/// Monitor dimensions for sizing secondary dialogs, falling back to generous desktop defaults
/// when no monitor surface is available yet.
pub(crate) fn monitor_work_bounds(parent: Option<&gtk4::Window>) -> (i32, i32) {
    let monitor = parent
        .and_then(|parent| {
            parent.surface().and_then(|surface| {
                gtk4::prelude::WidgetExt::display(parent).monitor_at_surface(&surface)
            })
        })
        .or_else(|| {
            gdk::Display::default()
                .and_then(|display| display.monitors().item(0))
                .and_downcast::<gdk::Monitor>()
        });
    if let Some(monitor) = monitor {
        let geometry = monitor.geometry();
        return (geometry.width(), geometry.height());
    }
    parent
        .map(|parent| (parent.width().max(1280), parent.height().max(800)))
        .unwrap_or((1280, 800))
}

/// Target dialog size scaled by the effective interface/DPI zoom and clamped inside the monitor.
pub(crate) fn scaled_dialog_size(
    parent: Option<&gtk4::Window>,
    base_width: i32,
    base_height: i32,
    scale_percent: u32,
) -> (i32, i32) {
    let effective = crate::settings::effective_interface_scale_percent(scale_percent);
    let (mon_w, mon_h) = monitor_work_bounds(parent);
    dialog_size_for_scale(mon_w, mon_h, base_width, base_height, effective)
}

/// A non-modal window with a plugin's settings; Escape and Close shut it.
#[cfg(test)]
fn plugin_dialog(parent: &gtk4::Window, title: &str, content: &gtk4::Widget) -> gtk4::Window {
    fn has_notebook(widget: &gtk4::Widget) -> bool {
        if widget.is::<gtk4::Notebook>() {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if has_notebook(&current) {
                return true;
            }
            child = current.next_sibling();
        }
        false
    }
    plugin_dialog_for_scale(parent, title, content, 100, has_notebook(content))
}

fn plugin_dialog_for_scale(
    parent: &gtk4::Window,
    title: &str,
    content: &gtk4::Widget,
    scale_percent: u32,
    own_scroll: bool,
) -> gtk4::Window {
    if let Some(existing) = find_plugin_dialog(parent, title) {
        existing.present();
        return existing;
    }
    // GTK4 exposes monitor geometry, not the compositor's reserved work area.
    // Leave room for desktop panels and window decorations on every edge.
    let (mon_w, _) = monitor_work_bounds(Some(parent));
    let (mut width, height) = scaled_dialog_size(Some(parent), 620, 640, scale_percent);

    let window = gtk4::Window::builder()
        .title(if is_russian() {
            format!("{title}: настройки")
        } else {
            format!("{title}: settings")
        })
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(false)
        .resizable(true)
        .default_width(width)
        .default_height(height)
        .build();
    OPEN_PLUGIN_DIALOGS.with_borrow_mut(|dialogs| {
        dialogs.push((parent.downgrade(), title.to_string(), window.downgrade()));
    });
    window.connect_close_request(|win| {
        remove_plugin_dialog(win);
        glib::Propagation::Proceed
    });
    window.connect_destroy(remove_plugin_dialog);

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    if own_scroll {
        content.set_hexpand(true);
        content.set_vexpand(true);
        column.append(content);
    } else {
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .hexpand(true)
            .vexpand(true)
            .child(content)
            .build();
        column.append(&scroll);
    }
    let close = gtk4::Button::with_label(text("Close", "Закрыть"));
    close.add_css_class("close-action");
    close.set_halign(gtk4::Align::End);
    close.set_margin_top(8);
    close.set_margin_bottom(12);
    close.set_margin_end(12);
    {
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        });
    }
    column.append(&close);
    let keys = gtk4::EventControllerKey::new();
    {
        let weak = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if let Some(window) = weak.upgrade() {
                    window.close();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);
    crate::modal::style_window(&window, true);
    window.set_child(Some(&column));
    fn collect_notebooks(widget: &gtk4::Widget, out: &mut Vec<(gtk4::Notebook, bool)>) {
        if let Some(nb) = widget.downcast_ref::<gtk4::Notebook>() {
            out.push((nb.clone(), nb.is_scrollable()));
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            collect_notebooks(&current, out);
            child = current.next_sibling();
        }
    }
    let mut notebooks = Vec::new();
    collect_notebooks(content, &mut notebooks);
    for (nb, _) in &notebooks {
        nb.set_scrollable(false);
    }
    let (content_min_w, _, _, _) = content.measure(gtk4::Orientation::Horizontal, -1);
    for (nb, was_scrollable) in notebooks {
        nb.set_scrollable(was_scrollable);
    }
    if content_min_w + 16 > width {
        width = (content_min_w + 16).min((mon_w - 64).max(1));
        window.set_default_size(width, height);
    }
    window.present();
    window
}

#[cfg(test)]
fn dialog_size(width: i32, height: i32) -> (i32, i32) {
    dialog_size_for_scale(width, height, 620, 640, 100)
}

pub(crate) fn dialog_size_for_scale(
    width: i32,
    height: i32,
    base_width: i32,
    base_height: i32,
    scale_percent: u32,
) -> (i32, i32) {
    let scale = i32::try_from(scale_percent.max(100)).unwrap_or(100);
    let target_width = (base_width * scale + 50) / 100;
    let target_height = (base_height * scale + 50) / 100;
    (
        (width - 64).clamp(1, target_width),
        (height - 96).clamp(1, target_height),
    )
}

/// Unified top-of-dialog toggle bar ("Show the panel in new windows") shared by
/// AI assistant, SSH hosts, and Quick commands plugin settings.
pub(crate) fn startup_panel_bar(
    active: bool,
    edit: &Edit,
    set: fn(&mut Settings, bool),
) -> gtk4::Box {
    let label_text = text(
        "Show the panel in new windows",
        "Показывать панель в новых окнах",
    );
    let label = gtk4::Label::new(Some(label_text));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    let visible = switch(active, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |settings| set(settings, on))
    });
    visible.set_halign(gtk4::Align::End);
    visible.set_valign(gtk4::Align::Center);
    visible.update_property(&[gtk4::accessible::Property::Label(label_text)]);

    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    bar.set_margin_top(12);
    bar.set_margin_bottom(8);
    bar.set_margin_start(12);
    bar.set_margin_end(12);
    bar.append(&label);
    bar.append(&visible);
    bar
}

fn plugin_note(body: &str) -> gtk4::Label {
    let note = gtk4::Label::new(Some(body));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    note.set_width_chars(1);
    note.set_max_width_chars(56);
    note.add_css_class("dim-label");
    note.set_margin_top(8);
    note.set_margin_bottom(12);
    note.set_margin_start(12);
    note.set_margin_end(12);
    note
}

fn configure_ssh(state: &Rc<RefCell<Settings>>, edit: &Edit) -> gtk4::Widget {
    let grid = grid();

    let current = state.borrow().ssh_file_manager.clone();
    let field = entry(&current, {
        let edit = Rc::clone(edit);
        move |text: String| {
            let program = text.trim().to_string();
            edit(&move |s: &mut Settings| s.ssh_file_manager = program.clone());
        }
    });
    field.set_placeholder_text(Some(text(
        "empty: the system's default, or e.g. nautilus --new-window",
        "пусто: системная программа по умолчанию; например, nautilus --new-window",
    )));
    let browse = gtk4::Button::with_label("…");
    browse.set_size_request(28, 28);
    let browse_label = text("Choose a program", "Выбрать программу");
    crate::chrome::set_tooltip(&browse, browse_label);
    browse.update_property(&[gtk4::accessible::Property::Label(browse_label)]);
    {
        let field = field.clone();
        browse.connect_clicked(move |button| {
            let chooser = gtk4::FileDialog::new();
            chooser.set_title(text("File manager", "Файловый менеджер"));
            let field = field.clone();
            let parent = button.root().and_downcast::<gtk4::Window>();
            chooser.open(parent.as_ref(), gio::Cancellable::NONE, move |result| {
                if let Some(path) = result.ok().and_then(|file| file.path()) {
                    field.set_text(&path.to_string_lossy());
                    // Setting the text is not a commit; Enter in the field is.
                    field.emit_activate();
                }
            });
        });
    }
    let program = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    program.append(&field);
    program.append(&browse);
    row(
        &grid,
        0,
        text("File manager", "Файловый менеджер"),
        &program,
    );

    let detected = gtk4::Label::new(Some(&crate::file_manager::describe()));
    detected.set_xalign(0.0);
    detected.set_wrap(true);
    detected.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    detected.set_width_chars(1);
    detected.set_max_width_chars(40);
    detected.add_css_class("dim-label");
    grid.attach(&detected, 1, 1, 1, 1);

    let (key, reset) = shortcut_buttons(
        state,
        edit,
        "toggle-hosts",
        crate::shortcut::DEFAULT_TOGGLE_HOSTS,
    );
    let keys = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    keys.append(&key);
    keys.append(&reset);
    row(
        &grid,
        2,
        text(
            "Show or hide the host list",
            "Показать или скрыть список узлов",
        ),
        &keys,
    );

    let auto_group = switch(state.borrow().ssh_auto_group, {
        let edit = Rc::clone(edit);
        move |on: bool| edit(&move |s: &mut Settings| s.ssh_auto_group = on)
    });
    row(
        &grid,
        3,
        text(
            "Automatically group connections by host group",
            "Автоматически группировать подключения по группам узлов",
        ),
        &auto_group,
    );
    let group_note = gtk4::Label::new(Some(text(
        "New tab groups use the host group's name and colour only when created. Existing tab groups keep their settings.",
        "Новые группы вкладок получают название и цвет группы узлов только при создании. Существующие группы вкладок сохраняют свои настройки.",
    )));
    group_note.set_xalign(0.0);
    group_note.set_wrap(true);
    group_note.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    group_note.set_width_chars(1);
    group_note.set_max_width_chars(40);
    group_note.add_css_class("dim-label");
    grid.attach(&group_note, 0, 4, 2, 1);

    let note = plugin_note(text(
        "“Open SFTP in file manager” in a host's menu runs the command with an sftp:// address \
         added to it (a program and its options, no shell). Without one, the system's default \
         for such links is used. Click the key to set another \
         (Backspace turns it off); F-keys can be used alone, but then programs in the terminal \
         no longer get them.",
        "Пункт «Открыть SFTP в файловом менеджере» в меню узла запускает эту команду с \
         добавленным адресом sftp:// (программа и её параметры, без оболочки). Если команда не \
         задана, используется системная программа по умолчанию для таких ссылок. Щёлкните \
         сочетание клавиш, чтобы задать другое (Backspace отключает его). Функциональные клавиши \
         можно использовать отдельно, но тогда программы в терминале их не получают.",
    ));

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.append(&startup_panel_bar(
        state.borrow().ssh_manager_panel_visible,
        edit,
        |s, on| {
            s.ssh_manager_panel_visible = on;
        },
    ));
    column.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    column.append(&grid);
    column.append(&note);
    column.upcast()
}

thread_local! {
    static OPEN_RECORD_CONTROLS: RefCell<Vec<Weak<RecordControls>>> =
        const { RefCell::new(Vec::new()) };
}

pub(crate) fn refresh_open_record_settings() {
    let live: Vec<Rc<RecordControls>> = OPEN_RECORD_CONTROLS.with(|list| {
        let mut guard = list.borrow_mut();
        guard.retain(|weak| weak.strong_count() > 0);
        guard.iter().filter_map(Weak::upgrade).collect()
    });
    for controls in live {
        if !controls.op_busy.get() {
            controls.op_gen.set(controls.op_gen.get().wrapping_add(1));
        }
        if let Some(present) = crate::record::cached_keyring_has_password() {
            controls.keyring_known.set(true);
            controls.has_keyring_pw.set(present);
            if present && controls.status_is_hint.get() {
                controls.set_status(false, "");
            }
        }
        controls.refresh_ui();
    }
}

struct RecordControls {
    encrypt: WeakRef<gtk4::Switch>,
    key_field: WeakRef<gtk4::PasswordEntry>,
    key_save: WeakRef<gtk4::Button>,
    key_forget: WeakRef<gtk4::Button>,
    keyring_label: WeakRef<gtk4::Label>,
    status_label: WeakRef<gtk4::Label>,
    banner_frame: WeakRef<gtk4::Frame>,
    banner_label: WeakRef<gtk4::Label>,
    migrate_btn: WeakRef<gtk4::Button>,
    remove_legacy_btn: WeakRef<gtk4::Button>,
    remove_invalid_btn: WeakRef<gtk4::Button>,
    recheck_btn: WeakRef<gtk4::Button>,
    updating_switch: Cell<bool>,
    has_keyring_pw: Cell<bool>,
    keyring_known: Cell<bool>,
    has_env_pw: Cell<bool>,
    status_is_hint: Cell<bool>,
    op_busy: Cell<bool>,
    op_gen: Cell<u64>,
}

impl RecordControls {
    fn begin_op(&self) -> u64 {
        let next = self.op_gen.get().wrapping_add(1);
        self.op_gen.set(next);
        self.op_busy.set(true);
        self.refresh_ui();
        next
    }

    fn end_op(&self) {
        self.op_busy.set(false);
        self.refresh_ui();
    }

    fn set_status(&self, is_error: bool, message: &str) {
        self.status_is_hint.set(false);
        if let Some(label) = self.status_label.upgrade() {
            if is_error {
                label.add_css_class("error");
                label.remove_css_class("dim-label");
            } else {
                label.remove_css_class("error");
                label.add_css_class("dim-label");
            }
            label.set_label(message);
            label.set_visible(!message.is_empty());
        }
    }

    fn update_keyring_label(&self) {
        let Some(label) = self.keyring_label.upgrade() else {
            return;
        };
        let keyring_part = if !self.keyring_known.get() {
            text(
                "System keyring password: checking…",
                "Пароль в системном хранилище ключей: проверка…",
            )
        } else if self.has_keyring_pw.get() {
            text(
                "System keyring password: saved",
                "Пароль в системном хранилище ключей: сохранён",
            )
        } else {
            text(
                "System keyring password: not saved",
                "Пароль в системном хранилище ключей: не сохранён",
            )
        };
        let full = if self.has_env_pw.get() {
            if is_russian() {
                format!(
                    "{keyring_part}. Переменная KORTERM_RECORDINGS_PASSWORD задана и переопределяет хранилище ключей для новых записей и восстановления."
                )
            } else {
                format!(
                    "{keyring_part}. KORTERM_RECORDINGS_PASSWORD is set and overrides the keyring for new recordings and repair."
                )
            }
        } else {
            keyring_part.to_string()
        };
        label.set_label(&full);
    }

    fn update_button_sensitivity(&self) {
        let busy = self.op_busy.get();
        if let Some(field) = self.key_field.upgrade() {
            field.set_sensitive(!busy);
        }
        if let Some(btn) = self.key_save.upgrade() {
            btn.set_sensitive(!busy);
        }
        if let Some(btn) = self.key_forget.upgrade() {
            btn.set_sensitive(!busy && (!self.keyring_known.get() || self.has_keyring_pw.get()));
        }
        for weak in [
            &self.migrate_btn,
            &self.remove_legacy_btn,
            &self.remove_invalid_btn,
            &self.recheck_btn,
        ] {
            if let Some(btn) = weak.upgrade() {
                btn.set_sensitive(!busy);
            }
        }
        if busy {
            if let Some(sw) = self.encrypt.upgrade() {
                sw.set_sensitive(false);
            }
        }
    }

    fn refresh_ui(&self) {
        self.has_env_pw
            .set(korterm_record::env_password().is_some());
        self.update_keyring_label();
        let busy = self.op_busy.get();
        let set_vis = |weak: &WeakRef<gtk4::Button>, visible: bool| {
            if let Some(btn) = weak.upgrade() {
                btn.set_visible(visible);
            }
        };
        match korterm_record::inspect_config() {
            Ok(settings) => {
                self.has_env_pw.set(settings.has_env_password);
                self.update_keyring_label();
                if let Some(frame) = self.banner_frame.upgrade() {
                    frame.set_visible(false);
                }
                set_vis(&self.migrate_btn, false);
                set_vis(&self.remove_legacy_btn, false);
                set_vis(&self.remove_invalid_btn, false);
                set_vis(&self.recheck_btn, false);
                if let Some(sw) = self.encrypt.upgrade() {
                    self.updating_switch.set(true);
                    sw.set_active(settings.encrypted);
                    self.updating_switch.set(false);
                    sw.set_sensitive(!busy);
                }
            }
            Err(RecordingConfigError::PlaintextPasswordForbidden { path }) => {
                if let Some(sw) = self.encrypt.upgrade() {
                    sw.set_sensitive(false);
                }
                if let Some(frame) = self.banner_frame.upgrade() {
                    frame.set_visible(true);
                }
                set_vis(&self.recheck_btn, false);
                let kind = korterm_record::inspect_legacy_password_kind()
                    .unwrap_or(LegacyPasswordKind::InvalidValue);
                match kind {
                    LegacyPasswordKind::Secret => {
                        if let Some(label) = self.banner_label.upgrade() {
                            label.set_label(&legacy_secret_banner_text(&path));
                        }
                        set_vis(&self.migrate_btn, true);
                        set_vis(&self.remove_legacy_btn, true);
                        set_vis(&self.remove_invalid_btn, false);
                    }
                    LegacyPasswordKind::InvalidValue | LegacyPasswordKind::None => {
                        if let Some(label) = self.banner_label.upgrade() {
                            label.set_label(&legacy_invalid_banner_text(&path));
                        }
                        set_vis(&self.migrate_btn, false);
                        set_vis(&self.remove_legacy_btn, false);
                        set_vis(&self.remove_invalid_btn, true);
                    }
                }
            }
            Err(other) => {
                if let Some(sw) = self.encrypt.upgrade() {
                    sw.set_sensitive(false);
                }
                if let Some(frame) = self.banner_frame.upgrade() {
                    frame.set_visible(true);
                }
                if let Some(label) = self.banner_label.upgrade() {
                    label.set_label(&crate::record::format_config_error(&other));
                }
                set_vis(&self.migrate_btn, false);
                set_vis(&self.remove_legacy_btn, false);
                set_vis(&self.remove_invalid_btn, false);
                set_vis(&self.recheck_btn, true);
            }
        }
        self.update_button_sensitivity();
    }
}

fn legacy_secret_banner_text(path: &std::path::Path) -> String {
    if is_russian() {
        format!(
            "В {} найден открытый пароль («encryption.password»), что запрещено политикой \
             безопасности. Перенесите пароль в системное хранилище ключей или удалите это поле.",
            path.display()
        )
    } else {
        format!(
            "Plaintext \"encryption.password\" found in {}, which is not allowed. Move it to \
             the system keyring or remove this field from the file.",
            path.display()
        )
    }
}

fn legacy_invalid_banner_text(path: &std::path::Path) -> String {
    if is_russian() {
        format!(
            "В {} найдено некорректное или пустое поле «encryption.password», что запрещено. \
             Удалите это поле из файла конфигурации.",
            path.display()
        )
    } else {
        format!(
            "Invalid or empty \"encryption.password\" field found in {}, which is not allowed. \
             Remove this field from the configuration file.",
            path.display()
        )
    }
}

const RECORD_STYLE: &str = r#"
.record-plugin-settings button {
    min-width: 26px;
    min-height: 28px;
    padding: 4px 10px;
    margin: 0;
}
"#;

/// The settings of the session recording plugin: recording everything always, shortcut,
/// encryption configuration and system keyring password management.
fn configure_record(state: &Rc<RefCell<Settings>>, edit: &Edit) -> gtk4::Widget {
    crate::chrome_theme::register(RECORD_STYLE);
    let grid = grid();

    let always_label = text("Record everything, always", "Всегда записывать всё");
    let always = switch(state.borrow().record_always, {
        let edit = Rc::clone(edit);
        move |on: bool| edit(&move |s: &mut Settings| s.record_always = on)
    });
    always.set_halign(gtk4::Align::Start);
    always.update_property(&[gtk4::accessible::Property::Label(always_label)]);
    row(&grid, 0, always_label, &always);

    let (key, reset) = shortcut_buttons(state, edit, "record-tab", "");
    let keys = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    keys.append(&key);
    keys.append(&reset);
    row(&grid, 1, text("Record the tab", "Записать вкладку"), &keys);

    let encrypt_label = text("Encrypt new recordings", "Шифровать новые записи");
    let encrypt = gtk4::Switch::new();
    encrypt.set_widget_name("record-encrypt-switch");
    encrypt.set_halign(gtk4::Align::Start);
    encrypt.set_valign(gtk4::Align::Center);
    encrypt.update_property(&[gtk4::accessible::Property::Label(encrypt_label)]);
    row(&grid, 2, encrypt_label, &encrypt);

    let password_label = text("Recording password", "Пароль записей");
    let key_field = gtk4::PasswordEntry::new();
    key_field.set_show_peek_icon(true);
    key_field.set_hexpand(true);
    key_field.update_property(&[gtk4::accessible::Property::Label(password_label)]);
    key_field.set_placeholder_text(Some(text(
        "Password for system keyring",
        "Пароль для системного хранилища ключей",
    )));
    let key_save = gtk4::Button::with_label(text("Save", "Сохранить"));
    key_save.set_size_request(26, 28);
    let key_forget = gtk4::Button::with_label(text("Forget", "Забыть"));
    key_forget.set_size_request(26, 28);
    let key_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    key_box.append(&key_field);
    key_box.append(&key_save);
    key_box.append(&key_forget);
    row(&grid, 3, password_label, &key_box);

    key_field.connect_unmap(|entry| entry.set_text(""));

    let keyring_label = gtk4::Label::new(None);
    keyring_label.set_xalign(0.0);
    keyring_label.set_wrap(true);
    keyring_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    keyring_label.set_width_chars(1);
    keyring_label.set_max_width_chars(56);
    keyring_label.add_css_class("dim-label");
    keyring_label.set_margin_top(4);
    keyring_label.set_margin_start(12);
    keyring_label.set_margin_end(12);

    let status_label = gtk4::Label::new(None);
    status_label.set_widget_name("record-status-label");
    status_label.set_xalign(0.0);
    status_label.set_wrap(true);
    status_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    status_label.set_width_chars(1);
    status_label.set_max_width_chars(56);
    status_label.add_css_class("dim-label");
    status_label.set_margin_top(4);
    status_label.set_margin_start(12);
    status_label.set_margin_end(12);
    status_label.set_visible(false);

    let banner_label = gtk4::Label::new(None);
    banner_label.set_xalign(0.0);
    banner_label.set_wrap(true);
    banner_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    banner_label.set_width_chars(1);
    banner_label.set_max_width_chars(56);
    banner_label.add_css_class("error");

    let migrate_btn = gtk4::Button::with_label(text(
        "Move password to keyring",
        "Перенести пароль в хранилище ключей",
    ));
    migrate_btn.set_widget_name("record-migrate-button");
    migrate_btn.add_css_class("suggested-action");
    migrate_btn.set_size_request(26, 28);
    migrate_btn.set_halign(gtk4::Align::Start);

    let remove_legacy_btn =
        gtk4::Button::with_label(text("Remove from config.json", "Удалить из config.json"));
    remove_legacy_btn.set_widget_name("record-remove-legacy-button");
    remove_legacy_btn.set_size_request(26, 28);
    remove_legacy_btn.set_halign(gtk4::Align::Start);

    let remove_invalid_btn = gtk4::Button::with_label(text(
        "Remove invalid password field",
        "Удалить некорректное поле password",
    ));
    remove_invalid_btn.set_widget_name("record-remove-invalid-button");
    remove_invalid_btn.set_size_request(26, 28);
    remove_invalid_btn.set_halign(gtk4::Align::Start);

    let recheck_btn = gtk4::Button::with_label(text("Re-check", "Проверить снова"));
    recheck_btn.set_widget_name("record-recheck-button");
    recheck_btn.set_size_request(26, 28);
    recheck_btn.set_halign(gtk4::Align::Start);

    let banner_actions = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    banner_actions.set_halign(gtk4::Align::Start);
    banner_actions.append(&migrate_btn);
    banner_actions.append(&remove_legacy_btn);
    banner_actions.append(&remove_invalid_btn);
    banner_actions.append(&recheck_btn);

    let banner_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    banner_box.set_margin_top(10);
    banner_box.set_margin_bottom(10);
    banner_box.set_margin_start(12);
    banner_box.set_margin_end(12);
    banner_box.append(&banner_label);
    banner_box.append(&banner_actions);

    let banner_frame = gtk4::Frame::new(None);
    banner_frame.set_widget_name("record-config-banner");
    banner_frame.set_margin_top(8);
    banner_frame.set_margin_start(12);
    banner_frame.set_margin_end(12);
    banner_frame.set_child(Some(&banner_box));
    banner_frame.set_visible(false);

    let controls = Rc::new(RecordControls {
        encrypt: encrypt.downgrade(),
        key_field: key_field.downgrade(),
        key_save: key_save.downgrade(),
        key_forget: key_forget.downgrade(),
        keyring_label: keyring_label.downgrade(),
        status_label: status_label.downgrade(),
        banner_frame: banner_frame.downgrade(),
        banner_label: banner_label.downgrade(),
        migrate_btn: migrate_btn.downgrade(),
        remove_legacy_btn: remove_legacy_btn.downgrade(),
        remove_invalid_btn: remove_invalid_btn.downgrade(),
        recheck_btn: recheck_btn.downgrade(),
        updating_switch: Cell::new(false),
        has_keyring_pw: Cell::new(false),
        keyring_known: Cell::new(false),
        has_env_pw: Cell::new(korterm_record::env_password().is_some()),
        status_is_hint: Cell::new(false),
        op_busy: Cell::new(false),
        op_gen: Cell::new(0),
    });

    OPEN_RECORD_CONTROLS.with(|list| {
        let mut guard = list.borrow_mut();
        guard.retain(|weak| weak.strong_count() > 0);
        guard.push(Rc::downgrade(&controls));
    });

    controls.refresh_ui();

    // Initial asynchronous Secret Service status check. A newer user action advances `op_gen`
    // or closing the dialog drops widgets, superseding this result cleanly.
    {
        let controls = Rc::clone(&controls);
        let initial_gen = controls.op_gen.get();
        glib::spawn_future_local(async move {
            let result = crate::keyring::lookup_recording_password().await;
            if controls.op_gen.get() != initial_gen || controls.encrypt.upgrade().is_none() {
                return;
            }
            controls.keyring_known.set(true);
            match result {
                Ok(pw) => {
                    let present = pw.as_ref().is_some_and(|p| !p.is_empty());
                    controls.has_keyring_pw.set(present);
                    crate::record::set_cached_keyring_password(pw);
                    if present && controls.status_is_hint.get() {
                        controls.set_status(false, "");
                    }
                }
                Err(err) => {
                    controls.has_keyring_pw.set(false);
                    if !err.is_unavailable() {
                        let msg = if is_russian() {
                            format!("Не удалось проверить хранилище ключей: {err}")
                        } else {
                            format!("Could not check system keyring: {err}")
                        };
                        controls.set_status(true, &msg);
                    }
                }
            }
            controls.refresh_ui();
        });
    }

    encrypt.connect_active_notify({
        let controls = Rc::clone(&controls);
        move |sw| {
            if controls.updating_switch.get() {
                return;
            }
            let on = sw.is_active();
            match korterm_record::set_encryption_enabled(on) {
                Ok(()) => {
                    crate::notify_recording_config_changed();
                    if on && !controls.has_keyring_pw.get() && !controls.has_env_pw.get() {
                        controls.set_status(
                            false,
                            text(
                                "Encryption enabled in config.json. Save a recording password above (or set KORTERM_RECORDINGS_PASSWORD) before recording.",
                                "Шифрование включено в config.json. Сохраните пароль выше (или задайте KORTERM_RECORDINGS_PASSWORD) перед началом записи.",
                            ),
                        );
                        controls.status_is_hint.set(true);
                    } else if on {
                        controls.set_status(
                            false,
                            text(
                                "Encryption enabled for new recordings.",
                                "Шифрование новых записей включено.",
                            ),
                        );
                    } else {
                        controls.set_status(
                            false,
                            text(
                                "Encryption disabled for new recordings.",
                                "Шифрование новых записей отключено.",
                            ),
                        );
                    }
                }
                Err(err) => {
                    controls.updating_switch.set(true);
                    sw.set_active(!on);
                    controls.updating_switch.set(false);
                    let msg = crate::record::format_config_error(&err);
                    controls.set_status(true, &msg);
                }
            }
            controls.refresh_ui();
        }
    });

    let save_password: Rc<dyn Fn()> = {
        let controls = Rc::clone(&controls);
        Rc::new(move || {
            if controls.op_busy.get() {
                return;
            }
            let Some(field) = controls.key_field.upgrade() else {
                return;
            };
            let password = Zeroizing::new(field.text().to_string());
            field.set_text("");
            if password.is_empty() {
                controls.set_status(
                    true,
                    text("Enter a password first.", "Сначала введите пароль."),
                );
                return;
            }
            let gen = controls.begin_op();
            let controls = Rc::clone(&controls);
            glib::spawn_future_local(async move {
                let stored = crate::keyring::store_recording_password(&password).await;
                if controls.op_gen.get() != gen {
                    return;
                }
                match stored {
                    Ok(()) => {
                        crate::record::set_cached_keyring_password(Some(password));
                        controls.keyring_known.set(true);
                        controls.has_keyring_pw.set(true);
                        controls.set_status(
                            false,
                            text(
                                "Recording password saved in system keyring.",
                                "Пароль записей сохранён в системном хранилище ключей.",
                            ),
                        );
                        crate::notify_recording_config_changed();
                    }
                    Err(err) => {
                        let msg = if is_russian() {
                            format!("Не удалось сохранить пароль: {err}")
                        } else {
                            format!("Could not save recording password: {err}")
                        };
                        controls.set_status(true, &msg);
                    }
                }
                controls.end_op();
            });
        })
    };
    {
        let save_password = Rc::clone(&save_password);
        key_save.connect_clicked(move |_| save_password());
    }
    key_field.connect_activate(move |_| save_password());

    key_forget.connect_clicked({
        let controls = Rc::clone(&controls);
        move |_| {
            if controls.op_busy.get() {
                return;
            }
            let gen = controls.begin_op();
            let controls = Rc::clone(&controls);
            glib::spawn_future_local(async move {
                let removed = crate::keyring::remove_recording_password().await;
                if controls.op_gen.get() != gen {
                    return;
                }
                match removed {
                    Ok(()) => {
                        crate::record::set_cached_keyring_password(None);
                        controls.keyring_known.set(true);
                        controls.has_keyring_pw.set(false);
                        controls.set_status(
                            false,
                            text(
                                "Saved recording password forgotten.",
                                "Сохранённый пароль записей удалён.",
                            ),
                        );
                        crate::notify_recording_config_changed();
                    }
                    Err(err) => {
                        let msg = if is_russian() {
                            format!("Не удалось удалить пароль: {err}")
                        } else {
                            format!("Could not forget recording password: {err}")
                        };
                        controls.set_status(true, &msg);
                    }
                }
                controls.end_op();
            });
        }
    });

    migrate_btn.connect_clicked({
        let controls = Rc::clone(&controls);
        move |_| {
            if controls.op_busy.get() {
                return;
            }
            match korterm_record::read_legacy_password() {
                Ok(LegacyPassword::Secret(secret)) => {
                    let gen = controls.begin_op();
                    let controls = Rc::clone(&controls);
                    glib::spawn_future_local(async move {
                        let stored = crate::keyring::store_recording_password(&secret).await;
                        if controls.op_gen.get() != gen {
                            return;
                        }
                        match stored {
                            Ok(()) => {
                                controls.keyring_known.set(true);
                                controls.has_keyring_pw.set(true);
                                crate::record::set_cached_keyring_password(Some(secret));
                                match korterm_record::strip_legacy_password(None) {
                                    Ok(()) => {
                                        controls.set_status(
                                            false,
                                            text(
                                                "Password moved to system keyring and removed from config.json.",
                                                "Пароль перенесён в системное хранилище ключей и удалён из config.json.",
                                            ),
                                        );
                                        crate::notify_recording_config_changed();
                                    }
                                    Err(err) => {
                                        let msg = crate::record::format_config_error(&err);
                                        controls.set_status(true, &msg);
                                    }
                                }
                            }
                            Err(err) => {
                                let msg = if is_russian() {
                                    format!(
                                        "Не удалось сохранить пароль в хранилище ключей; config.json не изменён: {err}"
                                    )
                                } else {
                                    format!(
                                        "Could not save password to system keyring; config.json was left unchanged: {err}"
                                    )
                                };
                                controls.set_status(true, &msg);
                            }
                        }
                        controls.end_op();
                    });
                }
                Ok(_) => controls.refresh_ui(),
                Err(err) => {
                    let msg = crate::record::format_config_error(&err);
                    controls.set_status(true, &msg);
                    controls.refresh_ui();
                }
            }
        }
    });

    remove_legacy_btn.connect_clicked({
        let controls = Rc::clone(&controls);
        move |btn| {
            if controls.op_busy.get() {
                return;
            }
            let parent = btn.root().and_downcast::<gtk4::Window>();
            let controls = Rc::clone(&controls);
            crate::modal::confirm(
                parent.as_ref(),
                text(
                    "Remove plaintext password from config.json?",
                    "Удалить открытый пароль из config.json?",
                ),
                text(
                    "Removing encryption.password without moving it to the keyring keeps encryption settings as they are, and opening existing encrypted recordings will still require entering that password.",
                    "Удаление encryption.password без переноса в хранилище ключей оставит настройки шифрования как есть; для просмотра существующих зашифрованных записей по-прежнему понадобится этот пароль.",
                ),
                text("Cancel", "Отмена"),
                text("Remove", "Удалить"),
                crate::modal::ConfirmStyle::Destructive,
                move |accepted| {
                    if !accepted {
                        return;
                    }
                    match korterm_record::strip_legacy_password(None) {
                        Ok(()) => {
                            controls.set_status(
                                false,
                                text(
                                    "Plaintext password removed from config.json.",
                                    "Открытый пароль удалён из config.json.",
                                ),
                            );
                            crate::notify_recording_config_changed();
                        }
                        Err(err) => {
                            let msg = crate::record::format_config_error(&err);
                            controls.set_status(true, &msg);
                        }
                    }
                    controls.refresh_ui();
                },
            );
        }
    });

    remove_invalid_btn.connect_clicked({
        let controls = Rc::clone(&controls);
        move |_| {
            if controls.op_busy.get() {
                return;
            }
            match korterm_record::inspect_legacy_password_kind() {
                Ok(LegacyPasswordKind::InvalidValue | LegacyPasswordKind::None) => {
                    match korterm_record::strip_legacy_password(None) {
                        Ok(()) => {
                            controls.set_status(
                                false,
                                text(
                                    "Invalid password field removed from config.json.",
                                    "Некорректное поле password удалено из config.json.",
                                ),
                            );
                            crate::notify_recording_config_changed();
                        }
                        Err(err) => {
                            let msg = crate::record::format_config_error(&err);
                            controls.set_status(true, &msg);
                        }
                    }
                }
                Ok(LegacyPasswordKind::Secret) => {
                    controls.set_status(
                        true,
                        text(
                            "config.json now contains a non-empty password; choose Move or Remove above.",
                            "В config.json теперь указан непустой пароль; выберите перенос или удаление выше.",
                        ),
                    );
                }
                Err(err) => {
                    let msg = crate::record::format_config_error(&err);
                    controls.set_status(true, &msg);
                }
            }
            controls.refresh_ui();
        }
    });

    recheck_btn.connect_clicked({
        let controls = Rc::clone(&controls);
        move |_| {
            if controls.op_busy.get() {
                return;
            }
            crate::notify_recording_config_changed();
            controls.refresh_ui();
        }
    });

    let recordings =
        gtk4::Button::with_label(text("Open session recordings…", "Открыть записи сеансов…"));
    recordings.set_widget_name("record-open-recordings-button");
    recordings.set_size_request(26, 28);
    recordings.connect_clicked(|btn| {
        let parent = btn.root().and_downcast::<gtk4::Window>();
        crate::open_session_recordings(parent.as_ref());
    });
    recordings.set_halign(gtk4::Align::Start);
    recordings.set_margin_top(10);
    recordings.set_margin_start(12);

    let note = plugin_note(text(
        "What the terminal shows is recorded, not the keys pressed: typed text is kept as it is \
         echoed on the screen, and a password typed at a prompt, which is not shown, is not \
         kept. KorTerm records each pane itself; an external korec executable is not required. \
         Recordings use korecord's format and are filed under the SSH host or “korterm”. They are \
         kept in KorTerm's own storage, so korec does not list them. With “Record everything, always” \
         every pane of every window is recorded from its start. When encryption is enabled, KorTerm \
         reads the password from the system keyring (Secret Service) or from KORTERM_RECORDINGS_PASSWORD; \
         plaintext passwords in config.json are refused.",
        "Записывается содержимое экрана терминала, а не нажатия клавиш: введённый текст \
         сохраняется так, как он отображается на экране, а пароль, вводимый в скрытом поле, не \
         сохраняется. KorTerm самостоятельно записывает каждую область; внешний исполняемый файл \
         korec не требуется. Записи используют формат korecord и сохраняются для SSH-узла или \
         «korterm». Они находятся в собственном хранилище KorTerm, поэтому korec их не выводит. \
         При включённом параметре «Всегда записывать всё» каждая область каждого окна записывается \
         с момента запуска. При включённом шифровании KorTerm берёт пароль из системного хранилища \
         ключей (Secret Service) или из переменной KORTERM_RECORDINGS_PASSWORD; открытые пароли в \
         config.json отклоняются.",
    ));

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.add_css_class("record-plugin-settings");
    column.append(&grid);
    column.append(&keyring_label);
    column.append(&status_label);
    column.append(&banner_frame);
    column.append(&recordings);
    column.append(&note);
    column.upcast()
}

/// The settings of the quick commands plugin: the commands themselves, in the order of the bar,
/// and the key that shows or hides it. The list is saved at once, in its own file.
fn configure_quick(state: &Rc<RefCell<Settings>>, edit: &Edit) -> gtk4::Widget {
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.set_vexpand(true);
    column.append(&startup_panel_bar(
        state.borrow().quick_commands_bar_visible,
        edit,
        |s, on| s.quick_commands_bar_visible = on,
    ));
    column.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    let path = crate::settings::config_dir().map(|dir| korterm_quick::default_path(&dir));

    let list = gtk4::ListBox::new();
    list.set_selection_mode(gtk4::SelectionMode::Single);
    list.set_activate_on_single_click(false);
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .min_content_height(220)
        .has_frame(true)
        .hexpand(true)
        .vexpand(true)
        .build();
    let error = gtk4::Label::new(None);
    error.set_xalign(0.0);
    error.set_wrap(true);
    error.set_max_width_chars(56);
    error.add_css_class("error");

    // What the list shows, so a button acts on the command the user saw.
    let shown: Rc<RefCell<Commands>> = Rc::new(RefCell::new(Commands::default()));
    let fill: Rc<dyn Fn(Option<usize>)> = {
        let list = list.clone();
        let error = error.clone();
        let shown = Rc::clone(&shown);
        let path = path.clone();
        Rc::new(move |select: Option<usize>| {
            while let Some(row) = list.row_at_index(0) {
                list.remove(&row);
            }
            error.set_label("");
            let loaded = match &path {
                Some(path) => Commands::load(path).map_err(|err| {
                    if is_russian() {
                        format!("Не удалось прочитать {}: {err}", path.display())
                    } else {
                        format!("Could not read {}: {err}", path.display())
                    }
                }),
                None => Err(text(
                    "There is no configuration directory.",
                    "Каталог конфигурации недоступен.",
                )
                .to_string()),
            };
            let commands = loaded.unwrap_or_else(|err| {
                error.set_label(&err);
                Commands::default()
            });
            if commands.iter_commands().next().is_none() {
                let empty = gtk4::Label::new(Some(text(
                    "No quick commands yet",
                    "Быстрых команд пока нет",
                )));
                empty.add_css_class("dim-label");
                empty.set_margin_top(12);
                empty.set_margin_bottom(12);
                let row = gtk4::ListBoxRow::new();
                row.set_child(Some(&empty));
                row.set_activatable(false);
                row.set_selectable(false);
                list.append(&row);
            }
            for (_, command) in commands.iter_commands() {
                let entry = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
                entry.set_margin_top(4);
                entry.set_margin_bottom(4);
                entry.set_margin_start(8);
                entry.set_margin_end(8);
                let name = gtk4::Label::new(Some(&command.name));
                name.set_xalign(0.0);
                name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                let first = gtk4::Label::new(Some(&quick_dialogs::preview(&command.text, 1)));
                first.set_xalign(0.0);
                first.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                first.add_css_class("dim-label");
                first.add_css_class("monospace");
                entry.append(&name);
                entry.append(&first);
                if command.hidden_from_bar {
                    let status = gtk4::Label::new(Some(text("Not on bar", "Не на панели")));
                    status.set_xalign(0.0);
                    entry.append(&status);
                }
                list.append(&entry);
            }
            let last = commands.iter_commands().count().saturating_sub(1);
            *shown.borrow_mut() = commands;
            if let Some(row) = select.and_then(|i| list.row_at_index(i.min(last) as i32)) {
                list.select_row(Some(&row));
            }
        })
    };
    fill(None);

    let selected = {
        let list = list.clone();
        let shown = Rc::clone(&shown);
        move || -> Option<(CommandLocation, Command)> {
            let index = usize::try_from(list.selected_row()?.index()).ok()?;
            let shown = shown.borrow();
            let (location, command) = shown.iter_commands().nth(index)?;
            Some((location, command.clone()))
        }
    };

    let button = |icon: &str, tooltip: &str| {
        let button = crate::tabler_icons::named_button(icon);
        button.set_size_request(28, 28);
        crate::chrome::set_tooltip(&button, tooltip);
        button.update_property(&[gtk4::accessible::Property::Label(tooltip)]);
        button
    };
    let add = button(
        "korterm-tabler-plus-symbolic",
        text("Add a command", "Добавить команду"),
    );
    let change = button(
        "korterm-tabler-edit-symbolic",
        text("Edit the command", "Изменить команду"),
    );
    let copy = button(
        "korterm-tabler-copy-symbolic",
        text("Duplicate the command", "Дублировать команду"),
    );
    let visibility =
        gtk4::Button::with_label(text("Show or hide on bar", "Показать или убрать с панели"));
    // The label changes with the selection ("Show on bar" / "Remove from bar"); reserve the
    // widest wording so the tool column and the list beside it never resize on selection.
    if let Some(label) = visibility.child().and_downcast::<gtk4::Label>() {
        let widest = [
            text("Show or hide on bar", "Показать или убрать с панели"),
            text("Show on bar", "Вернуть на панель"),
            text("Remove from bar", "Убрать с панели"),
        ]
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(19);
        label.set_width_chars(i32::try_from(widest).unwrap_or(19));
        label.set_max_width_chars(i32::try_from(widest).unwrap_or(19));
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    }
    let delete = button(
        "korterm-tabler-trash-symbolic",
        text("Delete from list", "Полностью удалить из списка"),
    );
    let tools = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    tools.set_valign(gtk4::Align::Start);
    for b in [&add, &change, &copy, &visibility, &delete] {
        tools.append(b);
    }

    let open_editor = {
        let path = path.clone();
        let fill = Rc::clone(&fill);
        let shown = Rc::clone(&shown);
        move |widget: &gtk4::Button, editing: Option<(CommandLocation, Command)>| {
            let (Some(parent), Some(path)) =
                (widget.root().and_downcast::<gtk4::Window>(), path.clone())
            else {
                return;
            };
            let select = editing.as_ref().and_then(|(location, _)| {
                shown
                    .borrow()
                    .iter_commands()
                    .position(|(candidate, _)| candidate == *location)
            });
            let initial = editing.as_ref().map(|(_, c)| c.clone()).unwrap_or_default();
            let fill = Rc::clone(&fill);
            quick_dialogs::editor(CommandForm {
                parent,
                path,
                editing,
                destination: quick_dialogs::NewCommandAt::BarEnd,
                initial,
                font: None,
                done: Rc::new(move || fill(select)),
            });
        }
    };
    {
        let open_editor = open_editor.clone();
        add.connect_clicked(move |b| open_editor(b, None));
    }
    {
        let open_editor = open_editor.clone();
        let selected = selected.clone();
        change.connect_clicked(move |b| {
            if let Some(found) = selected() {
                open_editor(b, Some(found));
            }
        });
    }
    {
        let change = change.clone();
        list.connect_row_activated(move |_, _| change.emit_clicked());
    }
    {
        let path = path.clone();
        let fill = Rc::clone(&fill);
        let shown = Rc::clone(&shown);
        let selected = selected.clone();
        copy.connect_clicked(move |button| {
            let (Some(path), Some((location, command))) = (path.clone(), selected()) else {
                return;
            };
            let snapshot = shown.borrow().clone();
            let parent = button.root().and_downcast::<gtk4::Window>();
            let done: Rc<dyn Fn()> = {
                let fill = Rc::clone(&fill);
                Rc::new(move || fill(None))
            };
            quick_dialogs::change(parent.as_ref(), &path, &done, |list| {
                let at = list.locate_in_snapshot(&snapshot, location, &command)?;
                list.duplicate_command(at)
            });
        });
    }
    {
        let path = path.clone();
        let fill = Rc::clone(&fill);
        let shown = Rc::clone(&shown);
        let selected = selected.clone();
        visibility.set_sensitive(false);
        let visibility_weak = visibility.downgrade();
        let shown_for_label = Rc::clone(&shown);
        list.connect_row_selected(move |_, row| {
            if let Some(button) = visibility_weak.upgrade() {
                button.set_sensitive(row.is_some());
                let hidden = row
                    .and_then(|row| usize::try_from(row.index()).ok())
                    .is_some_and(|index| {
                        shown_for_label
                            .borrow()
                            .iter_commands()
                            .nth(index)
                            .is_some_and(|(_, command)| command.hidden_from_bar)
                    });
                button.set_label(if hidden {
                    text("Show on bar", "Вернуть на панель")
                } else {
                    text("Remove from bar", "Убрать с панели")
                });
            }
        });
        visibility.connect_clicked(move |button| {
            let (Some(path), Some((location, command))) = (path.as_ref(), selected()) else {
                return;
            };
            let snapshot = shown.borrow().clone();
            let index = snapshot.iter_commands().position(|(at, _)| at == location);
            let parent = button.root().and_downcast::<gtk4::Window>();
            let fill = Rc::clone(&fill);
            let done: Rc<dyn Fn()> = Rc::new(move || fill(index));
            quick_dialogs::change(parent.as_ref(), path, &done, |list| {
                let at = list.locate_in_snapshot(&snapshot, location, &command)?;
                list.set_hidden_from_bar(at, !command.hidden_from_bar)
            });
        });
    }
    {
        let path = path.clone();
        let fill = Rc::clone(&fill);
        let shown = Rc::clone(&shown);
        delete.connect_clicked(move |b| {
            let (Some(parent), Some(path), Some((index, command))) = (
                b.root().and_downcast::<gtk4::Window>(),
                path.clone(),
                selected(),
            ) else {
                return;
            };
            let fill = Rc::clone(&fill);
            quick_dialogs::delete(
                &parent,
                path,
                index,
                command,
                shown.borrow().clone(),
                Rc::new(move || fill(None)),
            );
        });
    }

    let body = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    body.set_margin_top(12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_vexpand(true);
    body.append(&scroll);
    body.append(&tools);
    column.append(&body);
    error.set_margin_start(12);
    error.set_margin_end(12);
    column.append(&error);

    let grid = grid();
    let (bar_key, bar_reset) = shortcut_buttons(state, edit, "toggle-quick-bar", "");
    let bar_keys = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    bar_keys.append(&bar_key);
    bar_keys.append(&bar_reset);
    row(
        &grid,
        0,
        text("Show or hide the bar", "Показать или скрыть панель"),
        &bar_keys,
    );
    let (list_key, list_reset) = shortcut_buttons(
        state,
        edit,
        "quick-commands-list",
        crate::shortcut::DEFAULT_QUICK_COMMANDS_LIST,
    );
    let list_keys = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    list_keys.append(&list_key);
    list_keys.append(&list_reset);
    row(
        &grid,
        1,
        text("List every command", "Показать все команды"),
        &list_keys,
    );
    column.append(&grid);

    let where_ = path.as_ref().map_or_else(
        || "quick-commands.yaml".to_string(),
        |p| p.display().to_string(),
    );
    let note_text = if is_russian() {
        format!(
            "Команда с переносом строки в конце запускается щелчком; без переноса она только \
             вводится, а Enter нужно нажать вручную. Щёлкните кнопку правой кнопкой, чтобы выбрать \
             «Запустить», «Ввести без Enter» и другие действия. Список открывается и отдельным \
             сочетанием клавиш, содержит поиск и отправляет команду по Enter независимо от того, \
             показана ли панель. Список сразу сохраняется в {where_}; сочетания клавиш требуют \
             нажатия «Сохранить» в настройках. Одиночные функциональные клавиши перехватываются у \
             программ в терминале, поэтому у действия «Показать или скрыть панель» изначально нет \
             сочетания."
        )
    } else {
        format!(
            "A command ending with a line break runs when clicked; one without is only typed, and \
             Enter is yours to press. Right-click a button for Run, Type without Enter and the rest. \
             The list also opens on its own key, with a search and Enter to send, whether or not the \
             bar is shown. The list is saved at once in {where_}; a key needs Save in Preferences. \
             F-keys alone are taken from programs in the terminal; \"Show or hide the bar\" has none \
             at first for that reason."
        )
    };
    let note = gtk4::Label::new(Some(&note_text));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    note.set_width_chars(1);
    note.set_max_width_chars(56);
    note.add_css_class("dim-label");
    note.set_margin_top(8);
    note.set_margin_bottom(12);
    note.set_margin_start(12);
    note.set_margin_end(12);
    column.append(&note);
    column.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_dialog_defaults_leave_desktop_room() {
        assert_eq!(dialog_size(1024, 768), (620, 640));
        assert_eq!(dialog_size(800, 600), (620, 504));
        assert_eq!(dialog_size(640, 480), (576, 384));
    }

    #[test]
    fn plugin_dialog_scales_with_interface_zoom_and_clamps_to_monitor() {
        assert_eq!(dialog_size_for_scale(1920, 1080, 620, 640, 125), (775, 800));
        assert_eq!(dialog_size_for_scale(1920, 1080, 620, 640, 150), (930, 960));
        // Never shrinks below the 100% baseline and never overflows small monitors.
        assert_eq!(dialog_size_for_scale(1920, 1080, 620, 640, 75), (620, 640));
        assert_eq!(dialog_size_for_scale(800, 600, 620, 640, 150), (736, 504));
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_agent_page_wheel_reaches_last_setting() {
        gtk4::init().expect("VM GTK display");
        fn pump(millis: u64) {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        fn named(root: &gtk4::Widget, name: &str) -> Option<gtk4::Widget> {
            if root.widget_name() == name {
                return Some(root.clone());
            }
            let mut child = root.first_child();
            while let Some(widget) = child {
                if let Some(found) = named(&widget, name) {
                    return Some(found);
                }
                child = widget.next_sibling();
            }
            None
        }
        let parent = gtk4::Window::new();
        parent.present();
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let content = crate::ai_settings::configure(&state, &edit);
        let window = plugin_dialog(&parent, "AI wheel fixture", &content);
        fn find_notebook(widget: &gtk4::Widget) -> Option<gtk4::Notebook> {
            if let Some(nb) = widget.downcast_ref::<gtk4::Notebook>() {
                return Some(nb.clone());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                if let Some(found) = find_notebook(&current) {
                    return Some(found);
                }
                child = current.next_sibling();
            }
            None
        }
        let tabs = find_notebook(&content).expect("AI settings Notebook");
        tabs.set_current_page(Some(4));
        let scroll = tabs
            .nth_page(Some(4))
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .expect("agent page must own a ScrolledWindow");
        let viewport = scroll
            .child()
            .unwrap()
            .downcast::<gtk4::Viewport>()
            .unwrap();
        assert!(
            viewport.child().unwrap().is::<gtk4::Box>(),
            "agent page must not nest another vertical scroller inside its tab ScrolledWindow"
        );
        pump(400);
        let column = window.child().unwrap().downcast::<gtk4::Box>().unwrap();
        assert!(
            !column.first_child().unwrap().is::<gtk4::ScrolledWindow>(),
            "AI settings dialog must not wrap its Notebook in an outer ScrolledWindow"
        );
        scroll.vadjustment().set_value(0.0);
        pump(100);
        println!("AGENT_WHEEL_FIXTURE_READY");
        // A VM driver can also scroll physically while this window is available.
        pump(3000);
        scroll
            .vadjustment()
            .set_value(scroll.vadjustment().upper() - scroll.vadjustment().page_size());
        pump(200);
        let last = named(&content, "ai-episode-capture-minutes").unwrap();
        let last_bounds = last.compute_bounds(&window).unwrap();
        let footer = column
            .last_child()
            .unwrap()
            .compute_bounds(&window)
            .unwrap();
        assert!(last_bounds.y() >= 0.0, "last setting is above the viewport");
        assert!(
            last_bounds.y() + last_bounds.height() <= footer.y(),
            "wheel cannot reach last setting: {last_bounds:?}, footer {footer:?}"
        );
        window.close();
        parent.close();
    }

    #[test]
    #[ignore = "needs a GTK display; run separately under xvfb at 1024x768 and 800x600"]
    fn gtk_plugin_dialog_fits_desktop_and_scrolls_all_ai_prompts() {
        gtk4::init().expect("GTK display");
        let context = glib::MainContext::default();
        let pump = || {
            for _ in 0..30 {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let parent = gtk4::Window::new();
        parent.set_default_size(500, 350);
        parent.present();
        pump();
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let content = crate::ai_settings::configure(&state, &edit);
        let window = plugin_dialog(&parent, "AI", &content);
        pump();
        let monitor = gtk4::prelude::WidgetExt::display(&window)
            .monitor_at_surface(&window.surface().unwrap())
            .unwrap();
        let geometry = monitor.geometry();
        assert!(window.is_resizable());
        assert!(window.width() <= 620, "width {}", window.width());
        assert!(
            window.height() <= geometry.height() - 96,
            "height {}",
            window.height()
        );
        let column = window.child().unwrap().downcast::<gtk4::Box>().unwrap();
        assert!(
            !column.first_child().unwrap().is::<gtk4::ScrolledWindow>(),
            "AI settings dialog must use per-tab scrolling"
        );
        let close = column.last_child().unwrap();
        assert!(close.is_mapped());
        assert!(
            close.compute_bounds(&window).unwrap().y() + close.height() as f32
                <= window.height() as f32
        );
        fn find_notebook(widget: &gtk4::Widget) -> Option<gtk4::Notebook> {
            if let Some(nb) = widget.downcast_ref::<gtk4::Notebook>() {
                return Some(nb.clone());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                if let Some(found) = find_notebook(&current) {
                    return Some(found);
                }
                child = current.next_sibling();
            }
            None
        }
        let tabs = find_notebook(&content).expect("AI settings Notebook");
        assert_eq!(tabs.n_pages(), 5);
        let mut uppers = Vec::new();
        for page in 0..5 {
            tabs.set_current_page(Some(page));
            pump();
            let scroll = tabs
                .nth_page(Some(page))
                .unwrap()
                .downcast::<gtk4::ScrolledWindow>()
                .unwrap();
            let horizontal = scroll.hadjustment();
            assert!(
                horizontal.upper() <= horizontal.page_size() + 1.0,
                "AI page {page} requires horizontal scrolling: {} > {}",
                horizontal.upper(),
                horizontal.page_size()
            );
            uppers.push(scroll.vadjustment().upper());
        }
        for short_page in [0usize, 1, 3] {
            assert!(
                uppers[short_page] < uppers[4],
                "short AI page {short_page} ({}) should not inherit Agent scroll height ({})",
                uppers[short_page],
                uppers[4]
            );
        }
        tabs.set_current_page(Some(2));
        pump();
        let scroll = tabs
            .nth_page(Some(2))
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .unwrap();
        let viewport = scroll
            .child()
            .unwrap()
            .downcast::<gtk4::Viewport>()
            .unwrap();
        let prompts = viewport.child().unwrap();
        let cards = prompts.last_child().unwrap();
        let mut card = cards.first_child();
        let mut editors = 0;
        while let Some(widget) = card {
            if widget.has_css_class("ai-prompt-card") {
                editors += 1;
                let bounds = widget.compute_bounds(&prompts).unwrap();
                scroll.vadjustment().set_value(bounds.y() as f64);
                pump();
                let visible = widget.compute_bounds(&scroll).unwrap();
                assert!(visible.y() < scroll.height() as f32);
                assert!(visible.y() + visible.height() > 0.0);
            }
            card = widget.next_sibling();
        }
        assert!(editors > 0);
        let adjustment = scroll.vadjustment();
        assert!(adjustment.upper() > adjustment.page_size());
        adjustment.set_value(adjustment.upper());
        pump();
        let add = cards.last_child().unwrap();
        let bounds = add.compute_bounds(&scroll).unwrap();
        assert!(bounds.y() >= 0.0 && bounds.y() + bounds.height() <= scroll.height() as f32 + 1.0);
        assert!(close.is_mapped());
        window.close();
        parent.close();
    }

    #[test]
    #[ignore = "requires a GTK display; run separately"]
    fn gtk_quick_plugin_dialog_fills_vertical_space_scales_and_is_non_modal() {
        gtk4::init().expect("GTK display");
        crate::tabler_icons::init();
        let parent = gtk4::Window::new();
        parent.set_default_size(1280, 900);
        parent.present();
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let content = configure_quick(&state, &edit);
        let window = plugin_dialog_for_scale(&parent, "Quick commands", &content, 150, false);
        let pump = |ms: u64| {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        pump(200);
        assert!(!window.is_modal());
        let (mon_w, _) = monitor_work_bounds(Some(&parent));
        let expected_min_w = ((620 * 150 + 50) / 100).min(mon_w - 64);
        assert!(
            window.width() >= expected_min_w - 2,
            "scaled quick plugin dialog should widen to at least {expected_min_w}, got {}",
            window.width()
        );
        fn find_quick_list_scroll(widget: &gtk4::Widget) -> Option<gtk4::ScrolledWindow> {
            if let Some(scroll) = widget.downcast_ref::<gtk4::ScrolledWindow>() {
                if scroll
                    .child()
                    .and_then(|c| c.downcast::<gtk4::Viewport>().ok())
                    .and_then(|v| v.child())
                    .is_some_and(|c| c.is::<gtk4::ListBox>())
                    || scroll.child().is_some_and(|c| c.is::<gtk4::ListBox>())
                {
                    return Some(scroll.clone());
                }
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                if let Some(found) = find_quick_list_scroll(&current) {
                    return Some(found);
                }
                child = current.next_sibling();
            }
            None
        }
        let list_scroll = find_quick_list_scroll(content.upcast_ref()).expect("quick list scroll");
        assert!(
            list_scroll.height() > 260,
            "quick commands list should expand beyond its 220px minimum to fill dialog space, got {}",
            list_scroll.height()
        );
        // Selecting a command changes the wording of the visibility button; the list and the
        // tool column must keep their widths (no visible "jump" of the dialog layout).
        let width_before = list_scroll.width();
        let dialog_before = window.width();
        let list_box = list_scroll
            .child()
            .and_then(|c| {
                c.clone().downcast::<gtk4::ListBox>().ok().or_else(|| {
                    c.downcast::<gtk4::Viewport>()
                        .ok()?
                        .child()?
                        .downcast()
                        .ok()
                })
            })
            .expect("quick list box");
        let selectable = (0..)
            .map_while(|i| list_box.row_at_index(i))
            .find(|r| r.is_selectable());
        if let Some(row) = selectable {
            list_box.select_row(Some(&row));
            pump(150);
            assert_eq!(
                list_scroll.width(),
                width_before,
                "selecting a command must not resize the command list"
            );
            assert_eq!(
                window.width(),
                dialog_before,
                "selecting a command must not resize the dialog"
            );
        }
        window.close();
        parent.close();
    }

    struct RecordTestEnv {
        root: std::path::PathBuf,
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl RecordTestEnv {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "korterm-ui-record-{tag}-{}-{nanos}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("config/korterm/recordings")).unwrap();
            std::fs::create_dir_all(root.join("data")).unwrap();
            let saved = [
                "HOME",
                "XDG_CONFIG_HOME",
                "KORTERM_RECORDINGS_DATA_DIR",
                "KORTERM_RECORDINGS_PASSWORD",
                "DBUS_SESSION_BUS_ADDRESS",
            ]
            .into_iter()
            .map(|name| (name, std::env::var_os(name)))
            .collect();
            unsafe {
                std::env::set_var("HOME", root.join("home"));
                std::env::set_var("XDG_CONFIG_HOME", root.join("config"));
                std::env::set_var("KORTERM_RECORDINGS_DATA_DIR", root.join("data"));
                std::env::remove_var("KORTERM_RECORDINGS_PASSWORD");
                std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null");
            }
            Self { root, saved }
        }

        fn config_path(&self) -> std::path::PathBuf {
            self.root.join("config/korterm/recordings/config.json")
        }
    }

    impl Drop for RecordTestEnv {
        fn drop(&mut self) {
            unsafe {
                for (name, val) in &self.saved {
                    match val {
                        Some(val) => std::env::set_var(name, val),
                        None => std::env::remove_var(name),
                    }
                }
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn named_widget(root: &gtk4::Widget, name: &str) -> Option<gtk4::Widget> {
        if root.widget_name() == name {
            return Some(root.clone());
        }
        let mut child = root.first_child();
        while let Some(widget) = child {
            if let Some(found) = named_widget(&widget, name) {
                return Some(found);
            }
            child = widget.next_sibling();
        }
        None
    }

    fn wait_mapped_and_allocated(
        window: &gtk4::Window,
        widget: &impl IsA<gtk4::Widget>,
        pump: &impl Fn(u64),
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while std::time::Instant::now() < deadline {
            pump(25);
            if window.is_mapped() && widget.as_ref().width() > 0 && widget.as_ref().height() > 0 {
                return;
            }
        }
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_record_settings_shows_legacy_password_banner_and_cleans_config() {
        use std::os::unix::fs::PermissionsExt;
        gtk4::init().expect("VM GTK display");
        let env = RecordTestEnv::new("legacy");
        let pump = |ms: u64| {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };

        std::fs::write(
            env.config_path(),
            r#"{"encryption":{"enabled":true,"password":"dummy-legacy-test-value"}}"#,
        )
        .unwrap();

        let parent = gtk4::Window::new();
        parent.set_default_size(900, 700);
        parent.present();
        pump(150);
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let content = configure_record(&state, &edit);
        let window = plugin_dialog(&parent, "Session recording", &content);

        let banner = named_widget(&content, "record-config-banner").expect("banner");
        let encrypt = named_widget(&content, "record-encrypt-switch")
            .unwrap()
            .downcast::<gtk4::Switch>()
            .unwrap();
        let migrate = named_widget(&content, "record-migrate-button")
            .unwrap()
            .downcast::<gtk4::Button>()
            .unwrap();
        let remove_legacy = named_widget(&content, "record-remove-legacy-button")
            .unwrap()
            .downcast::<gtk4::Button>()
            .unwrap();
        let open_recordings = named_widget(&content, "record-open-recordings-button")
            .unwrap()
            .downcast::<gtk4::Button>()
            .unwrap();

        wait_mapped_and_allocated(&window, &migrate, &pump);

        assert!(banner.is_visible());
        assert!(!encrypt.is_sensitive());
        assert!(migrate.is_visible());
        assert!(remove_legacy.is_visible());
        assert!(open_recordings.is_visible() && open_recordings.is_sensitive());
        assert!(
            migrate.width() >= 26 && migrate.height() >= 28,
            "migrate allocation=({}, {}), mapped={}",
            migrate.width(),
            migrate.height(),
            window.is_mapped()
        );
        assert!(
            remove_legacy.width() >= 26 && remove_legacy.height() >= 28,
            "remove_legacy allocation=({}, {}), mapped={}",
            remove_legacy.width(),
            remove_legacy.height(),
            window.is_mapped()
        );

        let scroll = window
            .child()
            .unwrap()
            .downcast::<gtk4::Box>()
            .unwrap()
            .first_child()
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .unwrap();
        let horiz = scroll.hadjustment();
        assert!(
            horiz.upper() <= horiz.page_size() + 1.0,
            "record dialog requires horizontal scroll: {} > {}",
            horiz.upper(),
            horiz.page_size()
        );
        window.close();
        pump(100);

        // Invalid-value legacy password offers direct removal and restores switch usability.
        std::fs::write(
            env.config_path(),
            r#"{"encryption":{"enabled":true,"password":123}}"#,
        )
        .unwrap();
        let content2 = configure_record(&state, &edit);
        let window2 = plugin_dialog(&parent, "Session recording", &content2);

        let banner2 = named_widget(&content2, "record-config-banner").unwrap();
        let encrypt2 = named_widget(&content2, "record-encrypt-switch")
            .unwrap()
            .downcast::<gtk4::Switch>()
            .unwrap();
        let remove_invalid = named_widget(&content2, "record-remove-invalid-button")
            .unwrap()
            .downcast::<gtk4::Button>()
            .unwrap();
        wait_mapped_and_allocated(&window2, &remove_invalid, &pump);

        assert!(banner2.is_visible());
        assert!(!encrypt2.is_sensitive());
        assert!(remove_invalid.is_visible());
        assert!(!named_widget(&content2, "record-migrate-button")
            .unwrap()
            .is_visible());

        remove_invalid.emit_clicked();
        pump(150);
        assert!(!banner2.is_visible());
        assert!(encrypt2.is_sensitive());
        assert!(encrypt2.is_active());
        assert_eq!(
            std::fs::metadata(env.config_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        encrypt2.set_active(false);
        pump(150);
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(env.config_path()).unwrap()).unwrap();
        assert!(written["encryption"].get("password").is_none());
        assert_eq!(written["encryption"]["enabled"], false);

        window2.close();
        parent.close();
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_record_settings_invalid_json_shows_error_and_rechecks() {
        gtk4::init().expect("VM GTK display");
        let env = RecordTestEnv::new("invalid-json");
        let pump = |ms: u64| {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };

        std::fs::write(env.config_path(), "{").unwrap();

        let parent = gtk4::Window::new();
        parent.set_default_size(900, 700);
        parent.present();
        pump(150);
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});
        let content = configure_record(&state, &edit);
        let window = plugin_dialog(&parent, "Session recording", &content);

        let banner = named_widget(&content, "record-config-banner").expect("banner");
        let encrypt = named_widget(&content, "record-encrypt-switch")
            .unwrap()
            .downcast::<gtk4::Switch>()
            .unwrap();
        let recheck = named_widget(&content, "record-recheck-button")
            .unwrap()
            .downcast::<gtk4::Button>()
            .unwrap();

        wait_mapped_and_allocated(&window, &recheck, &pump);

        assert!(banner.is_visible());
        assert!(!encrypt.is_sensitive());
        assert!(recheck.is_visible());

        let mut labels = Vec::new();
        fn collect_labels(w: &gtk4::Widget, out: &mut Vec<String>) {
            if let Some(l) = w.downcast_ref::<gtk4::Label>() {
                out.push(l.label().to_string());
            }
            let mut c = w.first_child();
            while let Some(child) = c {
                collect_labels(&child, out);
                c = child.next_sibling();
            }
        }
        collect_labels(&banner, &mut labels);
        assert!(
            labels
                .iter()
                .any(|t| t.contains(&env.config_path().display().to_string())),
            "error banner should name config path: {labels:?}"
        );

        std::fs::write(env.config_path(), r#"{"encryption":{"enabled":true}}"#).unwrap();
        recheck.emit_clicked();
        pump(150);

        assert!(!banner.is_visible());
        assert!(encrypt.is_sensitive());
        assert!(encrypt.is_active());

        window.close();
        parent.close();
    }
}
