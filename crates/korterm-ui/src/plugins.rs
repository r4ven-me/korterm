//! The Plugins page of Preferences: features that can be switched on and off, each with a gear
//! that opens the settings of that plugin alone. A plugin is a built-in module; this list is where
//! it is registered, so the page needs no change when another one is added.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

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
                gear.connect_clicked(move |button| {
                    let Some(parent) = button.root().and_downcast::<gtk4::Window>() else {
                        return;
                    };
                    if present_plugin_dialog(&parent, title) {
                        return;
                    }
                    let scale = state.borrow().interface_scale;
                    plugin_dialog_for_scale(&parent, title, &configure(&state, &edit), scale);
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
    plugin_dialog_for_scale(parent, title, content, 100)
}

fn plugin_dialog_for_scale(
    parent: &gtk4::Window,
    title: &str,
    content: &gtk4::Widget,
    scale_percent: u32,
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
    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .child(content)
        .build();
    column.append(&scroll);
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

    let (key, reset) = shortcut_buttons(state, edit, "toggle-hosts", "F2");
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

/// The settings of the session recording plugin: recording everything always, and the key that
/// records the tab.
fn configure_record(state: &Rc<RefCell<Settings>>, edit: &Edit) -> gtk4::Widget {
    let grid = grid();

    let always = switch(state.borrow().record_always, {
        let edit = Rc::clone(edit);
        move |on: bool| edit(&move |s: &mut Settings| s.record_always = on)
    });
    always.set_halign(gtk4::Align::Start);
    row(
        &grid,
        0,
        text("Record everything, always", "Всегда записывать всё"),
        &always,
    );

    let (key, reset) = shortcut_buttons(state, edit, "record-tab", "");
    let keys = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    keys.append(&key);
    keys.append(&reset);
    row(&grid, 1, text("Record the tab", "Записать вкладку"), &keys);

    let recordings =
        gtk4::Button::with_label(text("Open session recordings…", "Открыть записи сеансов…"));
    recordings.set_action_name(Some("win.show-recordings"));
    recordings.set_halign(gtk4::Align::Start);
    recordings.set_margin_top(8);
    recordings.set_margin_start(12);

    let note = plugin_note(text(
        "What the terminal shows is recorded, not the keys pressed: typed text is kept as it is \
         echoed on the screen, and a password typed at a prompt, which is not shown, is not \
         kept. KorTerm records each pane itself; an external korec executable is not required. \
         Recordings use korecord's format and are filed under the SSH host or “korterm”. They are \
         kept in KorTerm's own storage, so korec does not list them. With “Record everything, always” \
         every pane of every window is recorded from its start. Encrypted recordings need the \
          KORTERM_RECORDINGS_PASSWORD set.",
        "Записывается содержимое экрана терминала, а не нажатия клавиш: введённый текст \
         сохраняется так, как он отображается на экране, а пароль, вводимый в скрытом поле, не \
         сохраняется. KorTerm самостоятельно записывает каждую область; внешний исполняемый файл \
         korec не требуется. Записи используют формат korecord и сохраняются для SSH-узла или \
         «korterm». Они находятся в собственном хранилище KorTerm, поэтому korec их не выводит. \
         При включённом параметре «Всегда записывать всё» каждая область каждого окна записывается \
          с момента запуска. Для зашифрованных записей нужна переменная KORTERM_RECORDINGS_PASSWORD.",
    ));

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.append(&grid);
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
    let (list_key, list_reset) = shortcut_buttons(state, edit, "quick-commands-list", "F3");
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
        assert!(
            tabs.nth_page(Some(4)).unwrap().is::<gtk4::Box>(),
            "agent page must share the plugin dialog's scroll instead of nesting another scroller"
        );
        pump(400);
        let column = window.child().unwrap().downcast::<gtk4::Box>().unwrap();
        let scroll = column
            .first_child()
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .unwrap();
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
        let scroll = column
            .first_child()
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .unwrap();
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
        for page in 0..5 {
            tabs.set_current_page(Some(page));
            pump();
            let horizontal = scroll.hadjustment();
            assert!(
                horizontal.upper() <= horizontal.page_size() + 1.0,
                "AI page {page} requires horizontal scrolling: {} > {}",
                horizontal.upper(),
                horizontal.page_size()
            );
        }
        tabs.set_current_page(Some(2));
        pump();
        let prompts = tabs.nth_page(Some(2)).unwrap();
        let cards = prompts.last_child().unwrap();
        let mut card = cards.first_child();
        let mut editors = 0;
        while let Some(widget) = card {
            if widget.has_css_class("ai-prompt-card") {
                editors += 1;
                let bounds = widget.compute_bounds(&content).unwrap();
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
        let window = plugin_dialog_for_scale(&parent, "Quick commands", &content, 150);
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
}
