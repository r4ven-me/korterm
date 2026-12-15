//! Dialogs of the quick commands: the editor of a command, and the confirmations and error
//! messages that the bar and the plugin's settings share.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use korterm_quick::{Command, CommandDestination, CommandLocation, Commands, Error, Group, Item};

use crate::hosts_dialogs::{dialog, dialog_with_options, field, footer};
use crate::i18n::{is_russian, text};
use crate::prefs::{grid, row};

/// Longest name made from the first line of a command when none is given.
const DERIVED_NAME_CHARS: usize = 32;
const EDITOR_BASE_WIDTH: i32 = 760;
const EDITOR_BASE_HEIGHT: i32 = 540;

type OpenEditorEntry = (
    PathBuf,
    CommandLocation,
    Command,
    glib::WeakRef<gtk4::Window>,
);
type OpenNewEditorEntry = (
    glib::WeakRef<gtk4::Window>,
    PathBuf,
    glib::WeakRef<gtk4::Window>,
);

thread_local! {
    static OPEN_EDITORS: RefCell<Vec<OpenEditorEntry>> = const { RefCell::new(Vec::new()) };
    static OPEN_NEW_EDITORS: RefCell<Vec<OpenNewEditorEntry>> =
        const { RefCell::new(Vec::new()) };
}

fn find_open_editor(
    path: &Path,
    location: CommandLocation,
    expected: &Command,
) -> Option<gtk4::Window> {
    OPEN_EDITORS.with_borrow_mut(|editors| {
        editors.retain(|(_, _, _, win)| win.upgrade().is_some());
        editors
            .iter()
            .find(|(p, loc, cmd, _)| p == path && *loc == location && cmd == expected)
            .and_then(|(_, _, _, win)| win.upgrade())
    })
}

fn find_open_new_editor(parent: &gtk4::Window, path: &Path) -> Option<gtk4::Window> {
    OPEN_NEW_EDITORS.with_borrow_mut(|editors| {
        editors.retain(|(p, _, win)| p.upgrade().is_some() && win.upgrade().is_some());
        editors
            .iter()
            .find(|(p, open_path, _)| p.upgrade().as_ref() == Some(parent) && open_path == path)
            .and_then(|(_, _, win)| win.upgrade())
    })
}

fn remove_open_editor(window: &gtk4::Window) {
    OPEN_EDITORS.with_borrow_mut(|editors| {
        editors.retain(|(_, _, _, win)| win.upgrade().is_some_and(|w| w != *window));
    });
    OPEN_NEW_EDITORS.with_borrow_mut(|editors| {
        editors.retain(|(_, _, win)| win.upgrade().is_some_and(|w| w != *window));
    });
}

#[derive(Clone)]
pub enum NewCommandAt {
    BarEnd,
    Group(String),
}

/// What the command editor needs.
pub struct CommandForm {
    pub parent: gtk4::Window,
    pub path: PathBuf,
    /// The command being edited and where it was in the list; none for a new one.
    pub editing: Option<(CommandLocation, Command)>,
    /// The initial group choice for a new command; ignored while editing.
    pub destination: NewCommandAt,
    /// What the fields start with.
    pub initial: Command,
    /// The terminal's font (family and points) for the command; none is the default monospace.
    pub font: Option<(String, f32)>,
    /// Called after the command was saved.
    pub done: Rc<dyn Fn()>,
}

/// The first `lines` lines of `text`, with an ellipsis line when there are more.
pub fn preview(text: &str, lines: usize) -> String {
    let body = korterm_quick::split_run(text).0;
    let mut shown: Vec<&str> = body.lines().take(lines).collect();
    if body.lines().count() > lines {
        shown.push("…");
    }
    shown.join("\n")
}

/// A name for a command that was given none: its first line that is not blank, shortened.
fn derived_name(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let line = line.replace('\t', " ");
    let mut name: String = line.chars().take(DERIVED_NAME_CHARS).collect();
    if line.chars().count() > DERIVED_NAME_CHARS {
        name.push('…');
    }
    name
}

/// What a command will do, as said under its text in the editor.
fn behaviour_hint(command: &str) -> &'static str {
    if command.is_empty() {
        text(
            "A line break at the end runs the command; without one it is only typed.",
            "Перенос строки в конце запускает команду; без него команда только вводится.",
        )
    } else if korterm_quick::split_run(command).1 {
        text(
            "Ends with a line break: a click runs it.",
            "В конце есть перенос строки: щелчок запускает команду.",
        )
    } else {
        text(
            "No line break at the end: a click only types it, and you press Enter.",
            "В конце нет переноса строки: щелчок только вводит команду, а Enter нужно нажать вручную.",
        )
    }
}

/// Tells the user why something did not work.
pub fn report(parent: Option<&gtk4::Window>, message: &str, detail: &str) {
    eprintln!("korterm: {message}: {detail}");
    crate::modal::alert(parent, message, detail);
}

/// Changes the file and reports a failure; `done` runs after a change that was written.
pub fn change(
    parent: Option<&gtk4::Window>,
    path: &Path,
    done: &Rc<dyn Fn()>,
    edit: impl FnOnce(&mut Commands) -> Result<(), Error>,
) {
    match korterm_quick::update(path, edit) {
        Ok(()) => done(),
        Err(err) => report(
            parent,
            text(
                "The quick commands were not changed",
                "Быстрые команды не были изменены",
            ),
            &err.to_string(),
        ),
    }
}

/// Asks before deleting the command that was at `index`, then deletes it.
pub fn delete(
    parent: &gtk4::Window,
    path: PathBuf,
    location: CommandLocation,
    command: Command,
    snapshot: Commands,
    done: Rc<dyn Fn()>,
) {
    let message = if is_russian() {
        format!("Удалить быструю команду «{}»?", command.name)
    } else {
        format!("Delete the quick command “{}”?", command.name)
    };
    let weak = parent.downgrade();
    crate::modal::confirm(
        Some(parent),
        &message,
        &preview(&command.text, 10),
        text("Cancel", "Отмена"),
        text("Delete", "Удалить"),
        crate::modal::ConfirmStyle::Destructive,
        move |accepted| {
            if !accepted {
                return;
            }
            let parent = weak.upgrade();
            change(parent.as_ref(), &path, &done, |list| {
                let at = list.locate_in_snapshot(&snapshot, location, &command)?;
                list.remove_command(at)
            });
        },
    );
}

/// Asks before deleting a group while keeping its commands only in the library.
pub fn delete_group(parent: &gtk4::Window, path: PathBuf, expected: Group, done: Rc<dyn Fn()>) {
    let message = if is_russian() {
        format!("Удалить группу быстрых команд «{}»?", expected.name)
    } else {
        format!("Delete the quick-command group “{}”?", expected.name)
    };
    let weak = parent.downgrade();
    crate::modal::confirm(
        Some(parent),
        &message,
        text(
            "The group and its buttons will disappear from the bar. Its commands will stay in the all-commands list (F3).",
            "Группа и её кнопки исчезнут с панели. Команды останутся в общем списке (F3).",
        ),
        text("Cancel", "Отмена"),
        text("Delete", "Удалить"),
        crate::modal::ConfirmStyle::Destructive,
        move |accepted| {
            if !accepted {
                return;
            }
            let parent = weak.upgrade();
            change(parent.as_ref(), &path, &done, |list| {
                remove_expected_group(list, &expected)
            });
        },
    );
}

fn remove_expected_group(list: &mut Commands, expected: &Group) -> Result<(), Error> {
    let index = list
        .items
        .iter()
        .position(|item| matches!(item, Item::Group(group) if group.name == expected.name))
        .ok_or_else(|| {
            Error::Invalid(if is_russian() {
                format!("группа «{}» не найдена", expected.name)
            } else {
                format!("no group “{}”", expected.name)
            })
        })?;
    if !matches!(&list.items[index], Item::Group(group) if group == expected) {
        return Err(Error::Invalid(
            text(
                "The quick-command group changed while awaiting confirmation; retry using the updated list.",
                "Группа быстрых команд изменилась во время ожидания подтверждения; повторите действие с обновлённым списком.",
            )
            .into(),
        ));
    }
    list.remove_group(index)
}

/// The editor of a command: a name, the text as it will be sent, and whether to ask first.
pub fn editor(form: CommandForm) {
    let CommandForm {
        parent,
        path,
        editing,
        destination,
        initial,
        font,
        done,
    } = form;
    if let Some((location, old)) = &editing {
        if let Some(existing) = find_open_editor(&path, *location, old) {
            existing.present();
            return;
        }
    } else if let Some(existing) = find_open_new_editor(&parent, &path) {
        existing.present();
        return;
    }
    let loaded = match Commands::load(&path) {
        Ok(commands) => commands,
        Err(error) => {
            report(
                Some(&parent),
                text(
                    "Could not load quick commands",
                    "Не удалось загрузить быстрые команды",
                ),
                &error.to_string(),
            );
            return;
        }
    };
    let groups = if editing.is_none() {
        loaded
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Group(group) => Some(group.name.clone()),
                Item::Command(_) => None,
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let edit_snapshot = editing.as_ref().map(|_| loaded);
    let (default_w, default_h) = crate::plugins::scaled_dialog_size(
        Some(&parent),
        EDITOR_BASE_WIDTH,
        EDITOR_BASE_HEIGHT,
        crate::settings::interface_scale_percent(),
    );
    let window = dialog_with_options(
        &parent,
        if editing.is_some() {
            text("Edit quick command", "Изменить быструю команду")
        } else {
            text("New quick command", "Новая быстрая команда")
        },
        default_w,
        // A script may need room, and staying non-modal lets users copy from the terminal.
        true,
        false,
    );
    if let Some((location, old)) = &editing {
        OPEN_EDITORS.with_borrow_mut(|editors| {
            editors.push((path.clone(), *location, old.clone(), window.downgrade()));
        });
    } else {
        OPEN_NEW_EDITORS.with_borrow_mut(|editors| {
            editors.push((parent.downgrade(), path.clone(), window.downgrade()));
        });
    }
    window.connect_close_request(|win| {
        remove_open_editor(win);
        glib::Propagation::Proceed
    });
    window.connect_destroy(remove_open_editor);
    // The editor has no icon field, so an edited command keeps its icon.
    let icon = initial.icon.clone();
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let grid = grid();

    let name = field(
        &initial.name,
        text(
            "the first line of the command, if left empty",
            "первая строка команды, если оставить поле пустым",
        ),
    );
    row(&grid, 0, text("Name", "Название"), &name);
    if let Some(caption) = grid.child_at(0, 0) {
        caption.set_hexpand(false);
        caption.set_halign(gtk4::Align::Start);
    }

    let caption = gtk4::Label::new(Some(text("Command", "Команда")));
    caption.set_xalign(0.0);
    caption.set_yalign(0.0);
    let view = gtk4::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk4::WrapMode::None)
        .accepts_tab(true)
        .left_margin(10)
        .right_margin(10)
        .top_margin(8)
        .bottom_margin(10)
        .build();
    view.add_css_class("korterm-code-text");
    if let Some((family, points)) = &font {
        crate::paste_dialog::apply_font(&view, family, *points);
    }
    let buffer = view.buffer();
    buffer.set_text(&initial.text);
    crate::ai_markdown::apply_shell_buffer(&buffer);
    // GTK treats `_` as a word boundary in a TextView. Shell commands usually use it
    // inside identifiers, so a double click should select the complete whitespace-delimited
    // token instead of only the part between underscores.
    let word_click = gtk4::GestureClick::new();
    word_click.set_button(gdk::BUTTON_PRIMARY);
    word_click.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let buffer = buffer.clone();
        let view = view.clone();
        word_click.connect_pressed(move |gesture, presses, x, y| {
            if presses != 2 {
                return;
            }
            let Some(mut iter) = view.iter_at_location(x as i32, y as i32) else {
                return;
            };
            while iter.char().is_whitespace() {
                if !iter.forward_char() {
                    return;
                }
            }
            let mut start = iter;
            let mut end = iter;
            while start.backward_char() && !start.char().is_whitespace() {}
            if start.char().is_whitespace() {
                start.forward_char();
            }
            while end.forward_char() && !end.char().is_whitespace() {}
            buffer.select_range(&start, &end);
            gesture.set_state(gtk4::EventSequenceState::Claimed);
        });
    }
    view.add_controller(word_click);

    let code_frame = gtk4::Frame::new(None);
    code_frame.add_css_class("korterm-code-frame");
    code_frame.set_hexpand(true);
    code_frame.set_vexpand(true);
    let code_col = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    code_col.set_hexpand(true);
    code_col.set_vexpand(true);

    let code_header = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    code_header.add_css_class("korterm-code-header");
    let lang_label = gtk4::Label::new(Some("shell"));
    lang_label.set_xalign(0.0);
    lang_label.set_hexpand(true);
    lang_label.add_css_class("korterm-code-lang");
    code_header.append(&lang_label);

    let copy = gtk4::Button::new();
    copy.add_css_class("korterm-copy-button");
    let copy_content = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let copy_icon = crate::tabler_icons::named_image("korterm-tabler-copy-symbolic");
    copy_icon.set_pixel_size(14);
    let copy_text = gtk4::Label::new(Some(text("Copy", "Копировать")));
    copy_content.append(&copy_icon);
    copy_content.append(&copy_text);
    copy.set_child(Some(&copy_content));
    copy.update_property(&[gtk4::accessible::Property::Label(text(
        "Copy command",
        "Копировать команду",
    ))]);
    crate::chrome::set_tooltip(
        &copy,
        text("Copy exact command", "Копировать точную команду"),
    );
    {
        let buffer = buffer.clone();
        let copy_text_label = copy_text.downgrade();
        let idle_label = text("Copy", "Копировать").to_string();
        let copy_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
        copy.connect_clicked(move |_| {
            let (start, end) = buffer.bounds();
            let copied = buffer.text(&start, &end, true);
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&copied);
                display.primary_clipboard().set_text(&copied);
            }
            if let Some(label) = copy_text_label.upgrade() {
                let gen = copy_gen.get().wrapping_add(1);
                copy_gen.set(gen);
                label.set_text(text("Copied", "Скопировано"));
                let label_weak = label.downgrade();
                let idle_label = idle_label.clone();
                let copy_gen = std::rc::Rc::clone(&copy_gen);
                glib::timeout_add_local_once(std::time::Duration::from_millis(1400), move || {
                    if copy_gen.get() != gen {
                        return;
                    }
                    if let Some(label) = label_weak.upgrade() {
                        label.set_text(&idle_label);
                    }
                });
            }
        });
    }
    code_header.append(&copy);
    code_col.append(&code_header);

    let scroll = gtk4::ScrolledWindow::builder()
        .child(&view)
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .overlay_scrolling(false)
        .propagate_natural_width(false)
        .hexpand(true)
        .vexpand(true)
        .min_content_width(360)
        .min_content_height(96)
        .build();
    scroll.add_css_class("korterm-code-scroll");
    code_col.append(&scroll);
    code_frame.set_child(Some(&code_col));

    grid.attach(&caption, 0, 1, 1, 1);
    grid.attach(&code_frame, 1, 1, 1, 1);

    let wrap_check = gtk4::CheckButton::with_label(text("Wrap lines", "Переносить строки"));
    wrap_check.add_css_class("korterm-wrap-toggle");
    wrap_check.set_halign(gtk4::Align::Start);
    wrap_check.set_active(false);
    {
        let view_weak = view.downgrade();
        let scroll_weak = scroll.downgrade();
        wrap_check.connect_toggled(move |check| {
            let wrap = check.is_active();
            if let Some(view) = view_weak.upgrade() {
                view.set_wrap_mode(if wrap {
                    gtk4::WrapMode::WordChar
                } else {
                    gtk4::WrapMode::None
                });
            }
            if let Some(scroll) = scroll_weak.upgrade() {
                scroll.set_hscrollbar_policy(if wrap {
                    gtk4::PolicyType::Never
                } else {
                    gtk4::PolicyType::Automatic
                });
            }
        });
    }

    let hint = gtk4::Label::new(Some(behaviour_hint(&initial.text)));
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.set_width_chars(1);
    hint.set_max_width_chars(76);
    hint.add_css_class("dim-label");
    let cmd_meta = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    cmd_meta.append(&wrap_check);
    cmd_meta.append(&hint);
    grid.attach(&cmd_meta, 1, 2, 1, 1);
    buffer.connect_changed({
        let hint = hint.clone();
        move |buffer| {
            let (start, end) = buffer.bounds();
            hint.set_label(behaviour_hint(&buffer.text(&start, &end, true)));
        }
    });

    let confirm = gtk4::CheckButton::with_label(text(
        "Ask before sending",
        "Запрашивать подтверждение перед отправкой",
    ));
    crate::chrome::set_tooltip(
        &confirm,
        text(
            "Asks for confirmation before sending the command to the terminal",
            "Запрашивает подтверждение перед отправкой команды в терминал",
        ),
    );
    confirm.set_active(initial.confirm);
    grid.attach(&confirm, 1, 3, 1, 1);
    let group_picker = if editing.is_none() {
        let choices = std::iter::once(text("No group (quick bar)", "Без группы (на панели)"))
            .chain(groups.iter().map(String::as_str))
            .collect::<Vec<_>>();
        let picker = gtk4::DropDown::from_strings(&choices);
        if let NewCommandAt::Group(name) = &destination {
            picker.set_selected(
                groups
                    .iter()
                    .position(|group| group == name)
                    .map_or(gtk4::INVALID_LIST_POSITION, |index| index as u32 + 1),
            );
        }
        row(&grid, 4, text("Group", "Группа"), &picker);
        if let Some(caption) = grid.child_at(0, 4) {
            caption.set_hexpand(false);
            caption.set_halign(gtk4::Align::Start);
        }
        Some(picker)
    } else {
        None
    };
    let form_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    form_box.set_vexpand(true);
    grid.set_vexpand(true);
    form_box.append(&grid);

    let note = gtk4::Label::new(Some(text(
        "The text is sent as written. Several lines are sent as one paste where the shell \
         supports it (bash, zsh, fish), so nothing runs before the final line break. Ctrl+Enter saves.",
        "Текст отправляется без изменений. Если оболочка поддерживает это (bash, zsh, fish), \
         несколько строк вставляются как единое целое, поэтому до последнего переноса строки \
         ничего не запускается. Ctrl+Enter сохраняет команду.",
    )));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.set_width_chars(1);
    note.set_max_width_chars(76);
    note.add_css_class("dim-label");
    note.set_margin_top(8);
    note.set_margin_bottom(4);
    note.set_margin_start(12);
    note.set_margin_end(12);
    form_box.append(&note);

    // Keep height-for-width wrapping inside a non-propagating ScrolledWindow so widening
    // past a wrap-line boundary never raises the window's minimum width.
    let form_scroll = gtk4::ScrolledWindow::builder()
        .child(&form_box)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_height(false)
        .min_content_height(320)
        .hexpand(true)
        .vexpand(true)
        .build();
    column.append(&form_scroll);

    let (save, error) = footer(&window, &column);
    let first = name.clone();
    {
        let window = window.downgrade();
        save.connect_clicked(move |_| {
            let (start, end) = buffer.bounds();
            let text = buffer.text(&start, &end, true).to_string();
            let mut given = name.text().trim().to_string();
            if given.is_empty() {
                given = derived_name(&text);
            }
            let command = Command {
                name: given,
                text,
                icon: icon.clone(),
                confirm: confirm.is_active(),
                hidden_from_bar: initial.hidden_from_bar,
            };
            if let Err(err) = command.validate() {
                let message = if is_russian() {
                    format!("Некорректная команда: {err}")
                } else {
                    format!("Invalid command: {err}")
                };
                error.set_label(&message);
                return;
            }
            let result = korterm_quick::update(&path, |list| match &editing {
                Some((index, old)) => {
                    let at = match edit_snapshot.as_ref() {
                        Some(snapshot) => list.locate_in_snapshot(snapshot, *index, old)?,
                        None => list.locate(*index, old)?,
                    };
                    list.replace_command(at, command.clone())
                }
                None => {
                    let selected = group_picker.as_ref().map(gtk4::DropDown::selected);
                    let destination = match selected {
                        Some(0) => CommandDestination::Bar(list.items.len()),
                        Some(index) if index != gtk4::INVALID_LIST_POSITION => {
                            let name = &groups[index as usize - 1];
                            let (group, commands) = list
                                .items
                                .iter()
                                .enumerate()
                                .find_map(|(index, item)| match item {
                                    Item::Group(group) if group.name == *name => {
                                        Some((index, group.commands.len()))
                                    }
                                    _ => None,
                                })
                                .ok_or_else(|| {
                                    Error::Invalid(if is_russian() {
                                        format!("группы «{name}» больше нет в списке")
                                    } else {
                                        format!("the group “{name}” is no longer in the list")
                                    })
                                })?;
                            CommandDestination::Group {
                                group,
                                command: commands,
                            }
                        }
                        _ => {
                            return Err(Error::Invalid(
                                crate::i18n::text(
                                    "select a group or the quick bar",
                                    "выберите группу или панель быстрых команд",
                                )
                                .to_string(),
                            ))
                        }
                    };
                    list.insert_command(destination, command.clone())
                }
            });
            match result {
                Ok(()) => {
                    if let Some(window) = window.upgrade() {
                        window.close();
                    }
                    done();
                }
                Err(err) => {
                    let message = if is_russian() {
                        format!("Не удалось сохранить команду: {err}")
                    } else {
                        format!("Could not save the command: {err}")
                    };
                    error.set_label(&message);
                }
            }
        });
    }
    // Enter belongs to the text; Ctrl+Enter saves.
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let save = save.clone();
        keys.connect_key_pressed(move |_, key, _, state| {
            let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
            if enter && state.contains(gdk::ModifierType::CONTROL_MASK) {
                save.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);
    window.set_child(Some(&column));
    let (_, form_nat_h, _, _) = form_box.measure(gtk4::Orientation::Vertical, default_w);
    let (_, win_nat_h, _, _) = window.measure(gtk4::Orientation::Vertical, default_w);
    let extra = (form_nat_h - 320).max(0);
    let (_, mon_h) = crate::plugins::monitor_work_bounds(Some(&parent));
    let max_h = (mon_h - 96).max(320);
    window.set_default_size(default_w, (win_nat_h + extra).max(default_h).min(max_h));
    window.present();
    if initial.text.is_empty() {
        view.grab_focus();
    } else {
        first.grab_focus();
    }
}

/// What the group editor needs.
pub struct GroupForm {
    pub parent: gtk4::Window,
    pub path: PathBuf,
    /// The group being renamed, or `None` for a new, empty group.
    pub existing: Option<String>,
    /// Called after the group was saved.
    pub done: Rc<dyn Fn()>,
}

/// The editor of a group: just its name, as in "New group…"/"Rename group…" on the bar.
pub fn group_dialog(form: GroupForm) {
    let GroupForm {
        parent,
        path,
        existing,
        done,
    } = form;
    let window = dialog(
        &parent,
        if existing.is_some() {
            text("Rename group", "Переименовать группу")
        } else {
            text("New group", "Новая группа")
        },
        380,
    );
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let grid = grid();
    let name = field(
        existing.as_deref().unwrap_or(""),
        text("group name", "название группы"),
    );
    row(&grid, 0, text("Name", "Название"), &name);
    column.append(&grid);

    let (save, error) = footer(&window, &column);
    let first = name.clone();
    {
        let window = window.downgrade();
        save.connect_clicked(move |_| {
            let new_name = name.text().trim().to_string();
            // Checked up front, as the command editor checks its own fields before saving:
            // an empty or too-long name is rejected here instead of only once `update()` reaches
            // `save()`'s own `validate()`.
            if let Err(err) = (Group {
                name: new_name.clone(),
                icon: None,
                commands: Vec::new(),
            })
            .validate()
            {
                let message = if is_russian() {
                    format!("Некорректная группа: {err}")
                } else {
                    format!("Invalid group: {err}")
                };
                error.set_label(&message);
                return;
            }
            let result = korterm_quick::update(&path, |list| match &existing {
                Some(old) => {
                    let index = list
                        .items
                        .iter()
                        .position(|item| matches!(item, Item::Group(group) if group.name == *old))
                        .ok_or_else(|| {
                            Error::Invalid(if is_russian() {
                                format!("группа «{old}» не найдена")
                            } else {
                                format!("no group “{old}”")
                            })
                        })?;
                    list.rename_group(index, &new_name)
                }
                None => {
                    if !list.add_group(list.items.len(), &new_name) {
                        return Err(Error::Invalid(if is_russian() {
                            format!("группа «{new_name}» уже существует")
                        } else {
                            format!("the group “{new_name}” already exists")
                        }));
                    }
                    Ok(())
                }
            });
            match result {
                Ok(()) => {
                    if let Some(window) = window.upgrade() {
                        window.close();
                    }
                    done();
                }
                Err(err) => {
                    let message = if is_russian() {
                        format!("Не удалось сохранить группу: {err}")
                    } else {
                        format!("Could not save the group: {err}")
                    };
                    error.set_label(&message);
                }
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

    fn deletion_group() -> Group {
        Group {
            name: "tools".into(),
            icon: Some("terminal".into()),
            commands: vec![
                Command {
                    name: "same".into(),
                    text: "echo test\n".into(),
                    icon: Some("command-icon".into()),
                    confirm: true,
                    hidden_from_bar: false,
                };
                2
            ],
        }
    }

    #[test]
    fn group_deletion_preserves_duplicate_commands_and_payload_at_current_position() {
        let expected = deletion_group();
        let outside = Item::Command(Command {
            name: "outside".into(),
            text: "pwd".into(),
            ..Default::default()
        });
        let mut list = Commands {
            items: vec![
                outside.clone(),
                Item::Group(expected.clone()),
                outside.clone(),
            ],
        };
        remove_expected_group(&mut list, &expected).unwrap();
        assert_eq!(
            list.items,
            vec![
                outside.clone(),
                Item::Command(Command {
                    hidden_from_bar: true,
                    ..expected.commands[0].clone()
                }),
                Item::Command(Command {
                    hidden_from_bar: true,
                    ..expected.commands[1].clone()
                }),
                outside,
            ]
        );
    }

    #[test]
    fn group_deletion_rejects_changed_or_missing_group_without_mutation() {
        let expected = deletion_group();
        let mut variants = Vec::new();
        let mut changed = expected.clone();
        changed.icon = None;
        variants.push(changed);
        let mut changed = expected.clone();
        changed.commands[0].text = "different".into();
        variants.push(changed);
        let mut changed = expected.clone();
        changed.name = "renamed".into();
        variants.push(changed);
        for actual in variants {
            let mut list = Commands {
                items: vec![Item::Group(actual)],
            };
            let before = list.clone();
            assert!(remove_expected_group(&mut list, &expected).is_err());
            assert_eq!(list, before);
        }
        assert!(remove_expected_group(&mut Commands::default(), &expected).is_err());
    }

    #[test]
    fn stale_group_deletion_preserves_file_bytes() {
        let expected = deletion_group();
        let mut actual = expected.clone();
        actual.commands.clear();
        let path = std::env::temp_dir().join(format!(
            "korterm-quick-dialog-stale-group-{}.yaml",
            std::process::id()
        ));
        Commands {
            items: vec![Item::Group(actual)],
        }
        .save(&path)
        .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(
            korterm_quick::update(&path, |list| remove_expected_group(list, &expected)).is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_name_is_made_from_the_first_line_that_is_not_blank() {
        assert_eq!(derived_name("\n  df -h\nls\n"), "df -h");
        assert_eq!(derived_name("a\tb"), "a b");
        let long = "x".repeat(40);
        let name = derived_name(&long);
        assert_eq!(name.chars().count(), DERIVED_NAME_CHARS + 1);
        assert!(name.ends_with('…'));
        assert_eq!(derived_name("\n\n"), "");
    }

    #[test]
    fn preview_keeps_the_first_lines() {
        assert_eq!(preview("a\nb\nc\n", 2), "a\nb\n…");
        assert_eq!(preview("a\nb\n", 2), "a\nb");
        assert_eq!(preview("ls", 10), "ls");
    }

    #[test]
    fn the_hint_follows_the_final_line_break() {
        assert!(behaviour_hint("ls\n").contains("runs"));
        assert!(behaviour_hint("ls").contains("only types"));
    }
}
#[test]
#[ignore = "requires a GTK display"]
fn gtk_new_command_can_select_a_group_before_saving() {
    gtk4::init().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quick.yaml");
    let mut commands = Commands::default();
    assert!(commands.add_group(0, "Work"));
    commands.save(&path).unwrap();
    let parent = gtk4::Window::new();
    parent.present();
    editor(CommandForm {
        parent: parent.clone(),
        path: path.clone(),
        editing: None,
        destination: NewCommandAt::BarEnd,
        initial: Command {
            text: "true".into(),
            ..Command::default()
        },
        font: None,
        done: Rc::new(|| {}),
    });
    let editor = gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk4::Window>().ok())
        .find(|window| window.transient_for().as_ref() == Some(&parent))
        .unwrap();
    fn find_grid(widget: &gtk4::Widget) -> Option<gtk4::Grid> {
        if let Ok(grid) = widget.clone().downcast::<gtk4::Grid>() {
            return Some(grid);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(found) = find_grid(&current) {
                return Some(found);
            }
            child = current.next_sibling();
        }
        None
    }
    let grid = find_grid(editor.upcast_ref()).unwrap();
    let group = grid
        .child_at(1, 4)
        .unwrap()
        .downcast::<gtk4::DropDown>()
        .unwrap();
    assert_eq!(group.selected(), 0);
    group.set_selected(1);
    editor
        .default_widget()
        .unwrap()
        .downcast::<gtk4::Button>()
        .unwrap()
        .emit_clicked();
    let commands = Commands::load(&path).unwrap();
    assert_eq!(commands.items.len(), 1);
    assert_eq!(commands.group("Work").unwrap().commands[0].text, "true");
    parent.close();
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_quick_command_editor_highlights_shell_and_toggles_wrap() {
    gtk4::init().unwrap();
    crate::tabler_icons::init();
    crate::chrome_theme::set_theme(
        &korterm_render::Theme::kornord_dark(),
        crate::settings::InterfaceColors::Terminal,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quick.yaml");
    Commands::default().save(&path).unwrap();
    let parent = gtk4::Window::new();
    parent.present();
    editor(CommandForm {
        parent: parent.clone(),
        path,
        editing: None,
        destination: NewCommandAt::BarEnd,
        initial: Command {
            text: "echo \"very long shell command for wrap check --flag\"".into(),
            ..Command::default()
        },
        font: None,
        done: Rc::new(|| {}),
    });
    let editor = gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk4::Window>().ok())
        .find(|window| window.transient_for().as_ref() == Some(&parent))
        .unwrap();

    let mut code_frame = false;
    let mut text_view: Option<gtk4::TextView> = None;
    let mut wrap_check: Option<gtk4::CheckButton> = None;
    let mut copy_btn = false;
    fn walk(widget: &gtk4::Widget, f: &mut impl FnMut(&gtk4::Widget)) {
        f(widget);
        let mut child = widget.first_child();
        while let Some(current) = child {
            walk(&current, f);
            child = current.next_sibling();
        }
    }
    walk(editor.upcast_ref(), &mut |w| {
        if w.has_css_class("korterm-code-frame") {
            code_frame = true;
        }
        if w.has_css_class("korterm-copy-button") {
            copy_btn = true;
        }
        if w.has_css_class("korterm-code-text") {
            text_view = w.clone().downcast::<gtk4::TextView>().ok();
        }
        if w.has_css_class("korterm-wrap-toggle") {
            wrap_check = w.clone().downcast::<gtk4::CheckButton>().ok();
        }
    });
    assert!(
        code_frame,
        "quick command editor must use rounded code frame"
    );
    assert!(copy_btn, "quick command editor must include Copy button");
    let view = text_view.expect("command TextView");
    let wrap = wrap_check.expect("Wrap lines checkbox");
    let scroll = view
        .ancestor(gtk4::ScrolledWindow::static_type())
        .and_downcast::<gtk4::ScrolledWindow>()
        .expect("code scroll");

    let buffer = view.buffer();
    let iter = buffer.start_iter();
    assert!(
        !iter.tags().is_empty(),
        "initial shell command must be highlighted"
    );
    buffer.set_text("echo \"Привет 🚀\" # коммент\nls --all");
    assert!(
        !buffer.start_iter().tags().is_empty(),
        "live edits must re-highlight shell buffer"
    );
    let comment_start = buffer.iter_at_offset("echo \"Привет 🚀\" ".chars().count() as i32);
    assert!(
        !comment_start.tags().is_empty(),
        "UTF-8 + emoji shell command must align comment highlight tag at exact char offset"
    );

    assert!(!wrap.is_active());
    assert_eq!(view.wrap_mode(), gtk4::WrapMode::None);
    assert_eq!(scroll.hscrollbar_policy(), gtk4::PolicyType::Automatic);

    let wait_mapped = |win: &gtk4::Window| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(600);
        while std::time::Instant::now() < deadline && win.width() == 0 {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let settle = std::time::Instant::now() + std::time::Duration::from_millis(60);
        while std::time::Instant::now() < settle {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    wait_mapped(&editor);

    let unwrapped_w = editor.width();
    assert!(
        unwrapped_w >= 500,
        "editor must realize at >= 500px, got {unwrapped_w}"
    );
    wrap.set_active(true);
    let until = std::time::Instant::now() + std::time::Duration::from_millis(40);
    while std::time::Instant::now() < until {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(view.wrap_mode(), gtk4::WrapMode::WordChar);
    assert_eq!(scroll.hscrollbar_policy(), gtk4::PolicyType::Never);
    assert!(
        (editor.width() - unwrapped_w).abs() <= 2,
        "Wrap lines must not widen editor ({unwrapped_w} -> {})",
        editor.width()
    );

    let opened_w = editor.width();
    let opened_h = editor.height();
    assert!(!editor.is_modal(), "quick command editor must be non-modal");
    let (mon_w, _) = crate::plugins::monitor_work_bounds(Some(&parent));
    if mon_w >= 830 {
        assert!(
            opened_w >= 700,
            "quick command editor should open wider (>= 700px), got {opened_w}"
        );
    }
    let widened_target = 900.max(opened_w + 160);
    editor.set_default_size(widened_target, opened_h);
    let until = std::time::Instant::now() + std::time::Duration::from_millis(120);
    while std::time::Instant::now() < until {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let widened_h = editor.height();
    let (min_width_after_widen, _, _, _) = editor.measure(gtk4::Orientation::Horizontal, widened_h);
    assert!(
        min_width_after_widen <= opened_w,
        "widened editor ({}x{widened_h}) must still allow shrinking back to {opened_w}, got min {min_width_after_widen}",
        editor.width()
    );
    editor.set_default_size(opened_w, widened_h);
    let until = std::time::Instant::now() + std::time::Duration::from_millis(120);
    while std::time::Instant::now() < until {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        editor.width() <= opened_w + 2,
        "editor must shrink back to {opened_w} after widening, got {}",
        editor.width()
    );

    editor.close();
    parent.close();
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_quick_command_editor_edit_mode_shrinks_back_after_widening() {
    gtk4::init().unwrap();
    crate::tabler_icons::init();
    crate::chrome_theme::set_theme(
        &korterm_render::Theme::kornord_dark(),
        crate::settings::InterfaceColors::Terminal,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quick.yaml");
    let cmd = Command {
        name: "Build KorTerm".into(),
        text: "gnome-terminal -- zsh -c \"cd /home/lans/Cloud/Projects/public/apps/korterm && cargo build\"\n".into(),
        icon: None,
        confirm: true,
                    hidden_from_bar: false,
    };
    Commands {
        items: vec![Item::Command(cmd.clone())],
    }
    .save(&path)
    .unwrap();
    let parent = gtk4::Window::new();
    parent.present();
    editor(CommandForm {
        parent: parent.clone(),
        path,
        editing: Some((CommandLocation::Bar(0), cmd.clone())),
        destination: NewCommandAt::BarEnd,
        initial: cmd,
        font: None,
        done: Rc::new(|| {}),
    });
    let editor = gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk4::Window>().ok())
        .find(|window| window.transient_for().as_ref() == Some(&parent))
        .unwrap();

    let pump = |ms: u64| {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    while editor.width() == 0 {
        pump(10);
    }
    pump(80);
    let opened_w = editor.width();
    let opened_h = editor.height();
    assert!(!editor.is_modal(), "edit command dialog must be non-modal");
    let (mon_w, _) = crate::plugins::monitor_work_bounds(Some(&parent));
    if mon_w >= 830 {
        assert!(
            opened_w >= 700,
            "edit command dialog should open wider (>= 700px), got {opened_w}"
        );
    }
    let (min_width_at_open, _, _, _) = editor.measure(gtk4::Orientation::Horizontal, opened_h);
    assert!(
        min_width_at_open <= opened_w,
        "opening editor ({opened_w}x{opened_h}) min width at current height ({min_width_at_open}) must not exceed opening width"
    );

    let widened_target = 920.max(opened_w + 160);
    editor.set_default_size(widened_target, opened_h);
    pump(120);
    let wide_w = editor.width();
    let wide_h = editor.height();
    let (min_width_after_widen, _, _, _) = editor.measure(gtk4::Orientation::Horizontal, wide_h);
    assert!(
        min_width_after_widen <= opened_w,
        "widened edit dialog ({wide_w}x{wide_h}) must keep min width ({min_width_after_widen}) <= {opened_w}"
    );

    editor.set_default_size(opened_w, wide_h);
    pump(120);
    let shrunk_w = editor.width();
    assert!(
        shrunk_w <= opened_w + 2,
        "edit dialog must shrink back from {wide_w} to {opened_w}, got {shrunk_w}"
    );

    editor.close();
    parent.close();
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_quick_command_editor_highlights_large_heredoc_and_keeps_size_on_focus_loss() {
    gtk4::init().unwrap();
    crate::tabler_icons::init();
    crate::chrome_theme::set_theme(
        &korterm_render::Theme::kornord_dark(),
        crate::settings::InterfaceColors::Terminal,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quick.yaml");
    let mut script = String::from(
        "sudo tee /root/kexec-wipe-run.sh >/dev/null <<'KEXEC_WIPE_SCRIPT_EOF'\n\
         #!/usr/bin/env bash\n\
         set -euo pipefail\n",
    );
    let comment = "# Проверка дисков перед запуском сценария\n";
    while script.len() < 26 * 1024 {
        script.push_str(comment);
    }
    script.push_str("TARGET_DISKS=(\"/dev/sda\" \"/dev/sdb\")\n");
    let cmd = Command {
        name: "kexec wipe".into(),
        text: script,
        icon: None,
        confirm: true,
        hidden_from_bar: false,
    };
    Commands {
        items: vec![Item::Command(cmd.clone())],
    }
    .save(&path)
    .unwrap();
    let parent = gtk4::Window::new();
    parent.set_default_size(1100, 800);
    parent.present();

    editor(CommandForm {
        parent: parent.clone(),
        path: path.clone(),
        editing: Some((CommandLocation::Bar(0), cmd.clone())),
        destination: NewCommandAt::BarEnd,
        initial: cmd.clone(),
        font: None,
        done: Rc::new(|| {}),
    });
    // Opening the same existing command again must reuse the open editor instead of stacking.
    editor(CommandForm {
        parent: parent.clone(),
        path,
        editing: Some((CommandLocation::Bar(0), cmd.clone())),
        destination: NewCommandAt::BarEnd,
        initial: cmd,
        font: None,
        done: Rc::new(|| {}),
    });
    let editors: Vec<gtk4::Window> = gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk4::Window>().ok())
        .filter(|window| window.transient_for().as_ref() == Some(&parent))
        .collect();
    assert_eq!(
        editors.len(),
        1,
        "existing command editor must not duplicate"
    );
    let editor = editors.into_iter().next().unwrap();
    assert!(!editor.is_modal());

    fn find_text_view(widget: &gtk4::Widget) -> Option<gtk4::TextView> {
        if let Some(view) = widget.downcast_ref::<gtk4::TextView>() {
            return Some(view.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(found) = find_text_view(&current) {
                return Some(found);
            }
            child = current.next_sibling();
        }
        None
    }
    let view = find_text_view(editor.upcast_ref()).expect("TextView");
    let buffer = view.buffer();
    assert!(
        !buffer.start_iter().tags().is_empty(),
        "line 1 (`sudo`) must be syntax-highlighted even for >25 KB scripts"
    );
    let tail_offset = buffer.char_count() - 32;
    assert!(
        !buffer.iter_at_offset(tail_offset).tags().is_empty(),
        "tail of >25 KB script must stay syntax-highlighted"
    );

    let pump = |ms: u64| {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    while editor.width() == 0 {
        pump(10);
    }
    pump(120);
    let opened_w = editor.width();
    let opened_h = editor.height();

    // Simulate clicking outside onto another window / parent and back (:backdrop transitions).
    let outside = gtk4::Window::new();
    outside.set_default_size(300, 200);
    outside.present();
    pump(180);
    parent.present();
    pump(180);
    assert!(
        (editor.width() - opened_w).abs() <= 2 && (editor.height() - opened_h).abs() <= 2,
        "editor must not grow when focus moves outside ({opened_w}x{opened_h} -> {}x{})",
        editor.width(),
        editor.height()
    );
    editor.present();
    pump(180);
    assert!(
        (editor.width() - opened_w).abs() <= 2 && (editor.height() - opened_h).abs() <= 2,
        "editor must keep size when refocused ({opened_w}x{opened_h} -> {}x{})",
        editor.width(),
        editor.height()
    );

    outside.close();
    editor.close();
    parent.close();
}
