//! Preferences window. Every accepted change is applied and saved immediately.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use kor_theme::Rgb;
use korterm_render::{Palette, Theme};

use crate::i18n::text;
use crate::settings::{LanguagePreference, Settings, TrayBadgeColor, TrayIconStyle, WindowGrid};
use crate::Ui;

/// Applies a change to the working settings.
pub(crate) type Edit = Rc<dyn Fn(&dyn Fn(&mut Settings))>;

fn apply_preference_change(
    state: &RefCell<Settings>,
    current: Settings,
    change: &dyn Fn(&mut Settings),
    apply: impl FnOnce(Settings) -> Result<(), String>,
    persist: impl FnOnce(&Settings) -> Result<(), String>,
) -> Result<(), String> {
    let mut next = current;
    change(&mut next);
    next.validate()
        .map_err(|error| format!("{}: {error}", text("Not applied", "Не применено")))?;
    apply(next.clone())
        .map_err(|error| format!("{}: {error}", text("Not applied", "Не применено")))?;
    *state.borrow_mut() = next.clone();
    persist(&next)
}

fn persist_preferences(
    settings: &Settings,
    path: Option<&std::path::Path>,
    sync_autostart: impl FnOnce(&Settings) -> std::io::Result<()>,
) -> Result<(), String> {
    let path = path.ok_or_else(|| {
        text(
            "Applied, but not saved: no configuration directory",
            "Применено, но не сохранено: каталог конфигурации недоступен",
        )
        .to_string()
    })?;
    settings.save(path).map_err(|error| {
        format!(
            "{}: {error}",
            text("Applied, but not saved", "Применено, но не сохранено")
        )
    })?;
    sync_autostart(settings).map_err(|error| {
        format!(
            "{}: {error}",
            text(
                "Settings saved, but autostart was not synchronized",
                "Настройки сохранены, но автозапуск не синхронизирован"
            )
        )
    })
}

fn close_button() -> gtk4::Button {
    let close = gtk4::Button::with_label(text("Close", "Закрыть"));
    close.connect_clicked(|button| {
        if let Some(window) = button.root().and_downcast::<gtk4::Window>() {
            window.close();
        }
    });
    close
}

fn protect_unsaved_close(window: &gtk4::Window, failed: Rc<Cell<bool>>) {
    let allow_close = Rc::new(Cell::new(false));
    let asking = Rc::new(Cell::new(false));
    window.connect_close_request(move |window| {
        if allow_close.get() {
            return glib::Propagation::Proceed;
        }
        gtk4::prelude::GtkWindowExt::set_focus(window, None::<&gtk4::Widget>);
        if !failed.get() {
            return glib::Propagation::Proceed;
        }
        if !asking.replace(true) {
            let weak = window.downgrade();
            let (allow_close, asking) = (allow_close.clone(), asking.clone());
            crate::modal::confirm(
                Some(window),
                text(
                    "Some changes could not be saved or applied completely.",
                    "Некоторые изменения не удалось сохранить или применить полностью.",
                ),
                text("Close anyway?", "Всё равно закрыть окно?"),
                text("Keep editing", "Продолжить редактирование"),
                text("Close anyway", "Всё равно закрыть"),
                crate::modal::ConfirmStyle::Primary,
                move |accepted| {
                    asking.set(false);
                    if accepted {
                        allow_close.set(true);
                        if let Some(window) = weak.upgrade() {
                            window.close();
                        }
                    }
                },
            );
        }
        glib::Propagation::Stop
    });
}

type Rebuilder = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

fn create_rebuilder(fill: impl Fn(&Rc<dyn Fn()>) + 'static) -> (Rebuilder, Rc<dyn Fn()>) {
    let rebuilder: Rebuilder = Rc::new(RefCell::new(None));
    let rebuild: Rc<dyn Fn()> = {
        let weak = Rc::downgrade(&rebuilder);
        Rc::new(move || {
            if let Some(slot) = weak.upgrade() {
                if let Some(func) = slot.borrow().clone() {
                    func();
                }
            }
        })
    };
    let rebuild_arg = Rc::clone(&rebuild);
    *rebuilder.borrow_mut() = Some(Rc::new(move || fill(&rebuild_arg)));
    (rebuilder, rebuild)
}

fn schedule_rebuild(rebuild: &Rc<dyn Fn()>) {
    let rebuild = Rc::clone(rebuild);
    glib::idle_add_local_once(move || rebuild());
}

fn preferences_dialog_size(
    parent: Option<&gtk4::Window>,
    column: &impl IsA<gtk4::Widget>,
    notebook: &gtk4::Notebook,
    scale: u32,
) -> (i32, i32) {
    let (base_w, base_h) = crate::plugins::scaled_dialog_size(parent, 620, 620, scale);
    notebook.set_scrollable(false);
    let (column_min_w, _, _, _) = column.measure(gtk4::Orientation::Horizontal, -1);
    notebook.set_scrollable(true);
    let (mon_w, mon_h) = crate::plugins::monitor_work_bounds(parent);
    let max_w = (mon_w - 64).max(320);
    let max_h = (mon_h - 96).max(320);
    (base_w.max(column_min_w + 16).min(max_w), base_h.min(max_h))
}

/// Opens the preferences window for `ui`.
pub fn open(ui: &Ui) {
    if let Some(existing) = ui
        .prefs_window
        .borrow()
        .as_ref()
        .and_then(|weak| weak.upgrade())
    {
        existing.present();
        return;
    }
    let current = ui.terminal.borrow().settings.clone();
    let state = Rc::new(RefCell::new(current));
    let status = gtk4::Label::new(None);
    status.set_xalign(0.0);
    status.set_wrap(true);
    let failed = Rc::new(Cell::new(false));
    let colors_expanded = Rc::new(Cell::new(false));

    // Apply and persist each committed change; closing the window needs no Save.
    let edit: Edit = {
        let state = Rc::clone(&state);
        let ui = ui.clone();
        let status = status.clone();
        let failed = failed.clone();
        Rc::new(move |change: &dyn Fn(&mut Settings)| {
            // Another preferences window or a plugin may have changed runtime settings.
            let current = ui.terminal.borrow().settings.clone();
            let previous_language = current.language;
            let previous_scale = current.interface_scale;
            let active = ui.active_profile.borrow().clone();
            match apply_preference_change(
                &state,
                current,
                change,
                |next| ui.apply_settings_everywhere(next),
                |settings| {
                    persist_preferences(settings, active.path.as_deref(), |settings| {
                        let is_startup_profile = crate::settings::config_dir().is_some_and(|dir| {
                            active.target
                                == crate::profiles::ProfileTarget::Named(
                                    crate::profiles::startup_profile_name(&dir),
                                )
                        });
                        if !active.explicit_cli && is_startup_profile {
                            crate::autostart::sync(settings)
                        } else {
                            Ok(())
                        }
                    })
                },
            ) {
                Ok(()) => {
                    failed.set(false);
                    let new_scale = state.borrow().interface_scale;
                    if new_scale != previous_scale {
                        let ui_weak = ui.this.clone();
                        glib::idle_add_local_once(move || {
                            let Some(ui) = ui_weak.upgrade() else {
                                return;
                            };
                            let Some(win) = ui
                                .prefs_window
                                .borrow()
                                .as_ref()
                                .and_then(glib::WeakRef::upgrade)
                            else {
                                return;
                            };
                            let Some(column) = win.child().and_then(|body| body.first_child())
                            else {
                                return;
                            };
                            let Some(notebook) =
                                column.first_child().and_downcast::<gtk4::Notebook>()
                            else {
                                return;
                            };
                            let parent_win = win.transient_for();
                            let (want_w, want_h) = preferences_dialog_size(
                                parent_win.as_ref(),
                                &column,
                                &notebook,
                                new_scale,
                            );
                            let cur_w = win.width();
                            let cur_h = win.height();
                            if want_w > cur_w || want_h > cur_h {
                                win.set_default_size(cur_w.max(want_w), cur_h.max(want_h));
                            }
                        });
                    }
                    status.set_label(if state.borrow().language != previous_language {
                        text(
                            "Saved; language changes after restart",
                            "Сохранено; язык изменится после перезапуска",
                        )
                    } else {
                        text("Applied and saved", "Применено и сохранено")
                    });
                }
                Err(reason) => {
                    failed.set(true);
                    status.set_label(&reason);
                }
            }
        })
    };

    let notebook = gtk4::Notebook::new();
    let (rebuilder, rebuild) = create_rebuilder({
        let notebook_weak = notebook.downgrade();
        let ui = ui.clone();
        let state = Rc::clone(&state);
        let edit = Rc::clone(&edit);
        let status_weak = status.downgrade();
        let failed = Rc::clone(&failed);
        let colors_expanded = Rc::clone(&colors_expanded);
        move |rebuild| {
            let Some(notebook) = notebook_weak.upgrade() else {
                return;
            };
            let Some(status) = status_weak.upgrade() else {
                return;
            };
            let current_page = notebook.current_page();
            let (current, theme_names) = {
                let t = ui.terminal.borrow();
                (
                    t.settings.clone(),
                    t.themes
                        .iter()
                        .map(|theme| theme.name.clone())
                        .collect::<Vec<_>>(),
                )
            };
            *state.borrow_mut() = current;
            if let Some(root) = notebook.root() {
                if root
                    .focus()
                    .is_some_and(|focus| focus.is_ancestor(&notebook))
                {
                    root.set_focus(None::<&gtk4::Widget>);
                }
            }
            let was_sensitive = notebook.is_sensitive();
            notebook.set_sensitive(false);
            while notebook.n_pages() > 0 {
                notebook.remove_page(Some(0));
            }
            notebook.append_page(
                &scrolled_page(&system_page(&state, &edit)),
                Some(&gtk4::Label::new(Some(text("System", "Система")))),
            );
            notebook.append_page(
                &scrolled_page(&profiles_page(
                    &ui, &state, &edit, &status, &failed, rebuild,
                )),
                Some(&gtk4::Label::new(Some(text("Profiles", "Профили")))),
            );
            notebook.append_page(
                &scrolled_page(&appearance_page(
                    &ui,
                    &state,
                    &edit,
                    &theme_names,
                    &colors_expanded,
                    &status,
                    &failed,
                    rebuild,
                )),
                Some(&gtk4::Label::new(Some(text("Appearance", "Оформление")))),
            );
            notebook.append_page(
                &scrolled_page(&behaviour_page(&state.borrow(), &edit)),
                Some(&gtk4::Label::new(Some(text("Behavior", "Поведение")))),
            );
            notebook.append_page(
                &scrolled_page(&crate::plugins::page(&state, &edit)),
                Some(&gtk4::Label::new(Some(text("Plugins", "Плагины")))),
            );
            notebook.append_page(
                &scrolled_page(&shortcuts_page(&state, &edit)),
                Some(&gtk4::Label::new(Some(text(
                    "Shortcuts",
                    "Сочетания клавиш",
                )))),
            );
            if let Some(page) = current_page {
                notebook.set_current_page(Some(page));
            }
            notebook.set_sensitive(was_sensitive);
        }
    });
    rebuild();

    // One footer line: the status text on the left, Close on the right.
    let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    status.set_hexpand(true);
    footer.append(&status);
    footer.append(&close_button());

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    column.set_margin_top(12);
    column.set_margin_bottom(12);
    column.set_margin_start(12);
    column.set_margin_end(12);
    column.set_hexpand(true);
    column.set_vexpand(true);
    notebook.set_scrollable(true);
    notebook.set_hexpand(true);
    notebook.set_vexpand(true);
    column.append(&notebook);
    column.append(&footer);

    let body = crate::modal::wrap_body(&column);
    let scale = state.borrow().interface_scale;
    let (default_width, default_height) =
        preferences_dialog_size(Some(ui.window.upcast_ref()), &column, &notebook, scale);
    let window = gtk4::Window::builder()
        .title(text("KorTerm preferences", "Настройки KorTerm"))
        .transient_for(&ui.window)
        .destroy_with_parent(true)
        .default_width(default_width)
        .default_height(default_height)
        .resizable(true)
        .child(&body)
        .build();
    crate::modal::style_window(&window, true);
    crate::modal::install_escape(&window);
    *ui.prefs_window.borrow_mut() = Some(window.downgrade());
    {
        let ui_weak = ui.this.clone();
        window.connect_destroy(move |_| {
            *rebuilder.borrow_mut() = None;
            if let Some(ui) = ui_weak.upgrade() {
                *ui.prefs_window.borrow_mut() = None;
            }
        });
    }
    protect_unsaved_close(&window, failed);
    window.present();
}

fn scrolled_page(child: &impl IsA<gtk4::Widget>) -> gtk4::ScrolledWindow {
    let widget = child.as_ref();
    widget.set_margin_bottom(12);
    let scroller = gtk4::ScrolledWindow::new();
    scroller.set_child(Some(widget));
    scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scroller.set_propagate_natural_height(false);
    scroller.set_min_content_height(240);
    scroller.set_vexpand(true);
    scroller
}

fn system_page(state: &Rc<RefCell<Settings>>, edit: &Edit) -> gtk4::Grid {
    let settings = state.borrow().clone();
    let grid = grid();
    let mut line = 0;

    let language = choice(
        &[
            text("System default", "Как в системе"),
            "English",
            "Русский",
        ],
        match settings.language {
            LanguagePreference::System => 0,
            LanguagePreference::English => 1,
            LanguagePreference::Russian => 2,
        },
        {
            let edit = Rc::clone(edit);
            move |index| {
                let language = match index {
                    1 => LanguagePreference::English,
                    2 => LanguagePreference::Russian,
                    _ => LanguagePreference::System,
                };
                edit(&move |settings| settings.language = language);
            }
        },
    );
    row(&grid, line, text("Language", "Язык"), &language);
    line += 1;
    let language_note = gtk4::Label::new(Some(text(
        "The language change takes effect after restarting KorTerm.",
        "Изменение языка вступит в силу после перезапуска KorTerm.",
    )));
    language_note.set_xalign(0.0);
    language_note.set_wrap(true);
    language_note.add_css_class("dim-label");
    grid.attach(&language_note, 0, line, 2, 1);
    line += 1;

    let restore_tabs = switch(settings.restore_tabs, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s: &mut Settings| s.restore_tabs = on)
    });
    row(
        &grid,
        line,
        text(
            "Restore sessions and tab groups on startup",
            "Восстанавливать сеансы и группы вкладок при запуске",
        ),
        &restore_tabs,
    );
    line += 1;
    let restore_note = gtk4::Label::new(Some(text(
        "Local tabs start new shells; SSH tabs wait for Connect; processes and output are not restored.",
        "В локальных вкладках запускаются новые оболочки; SSH-вкладки ждут подключения; процессы и вывод не восстанавливаются.",
    )));
    restore_note.set_xalign(0.0);
    restore_note.set_wrap(true);
    restore_note.add_css_class("dim-label");
    grid.attach(&restore_note, 0, line, 2, 1);
    line += 1;

    let tray_visible = switch(settings.tray_icon, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s| s.tray_icon = on)
    });
    row(
        &grid,
        line,
        text("Show tray icon", "Показывать значок в области уведомлений"),
        &tray_visible,
    );
    line += 1;

    let tray_style = choice(
        &[
            text("Color", "Цветной"),
            text("Light (for dark panels)", "Светлый (для тёмной панели)"),
            text("Dark (for light panels)", "Тёмный (для светлой панели)"),
        ],
        match settings.tray_icon_style {
            TrayIconStyle::Color => 0,
            TrayIconStyle::Light => 1,
            TrayIconStyle::Dark => 2,
        },
        {
            let edit = Rc::clone(edit);
            move |index| {
                let style = match index {
                    1 => TrayIconStyle::Light,
                    2 => TrayIconStyle::Dark,
                    _ => TrayIconStyle::Color,
                };
                edit(&move |s| s.tray_icon_style = style);
            }
        },
    );
    row(
        &grid,
        line,
        text("Tray icon style", "Стиль значка в трее"),
        &tray_style,
    );
    line += 1;

    let badge_colors = [
        TrayBadgeColor::None,
        TrayBadgeColor::Blue,
        TrayBadgeColor::Green,
        TrayBadgeColor::Yellow,
        TrayBadgeColor::Orange,
        TrayBadgeColor::Red,
        TrayBadgeColor::Purple,
    ];
    let tray_badge = choice(
        &[
            text("None", "Нет"),
            text("Blue", "Голубая"),
            text("Green", "Зелёная"),
            text("Yellow", "Жёлтая"),
            text("Orange", "Оранжевая"),
            text("Red", "Красная"),
            text("Purple", "Фиолетовая"),
        ],
        badge_colors
            .iter()
            .position(|color| *color == settings.tray_badge_color)
            .unwrap_or(0) as u32,
        {
            let edit = Rc::clone(edit);
            move |index| {
                if let Some(&color) = badge_colors.get(index as usize) {
                    edit(&move |s| s.tray_badge_color = color);
                }
            }
        },
    );
    row(
        &grid,
        line,
        text("Profile badge in tray", "Метка профиля в трее"),
        &tray_badge,
    );
    line += 1;

    for (label, value, set) in [
        (
            text("Start automatically", "Запускать автоматически"),
            settings.autostart,
            1,
        ),
        (
            text(
                "Start automatically hidden",
                "Запускать автоматически в скрытом виде",
            ),
            settings.autostart_hidden,
            2,
        ),
    ] {
        let control = switch(value, {
            let edit = Rc::clone(edit);
            move |on| match set {
                1 => edit(&move |s: &mut Settings| s.autostart = on),
                _ => edit(&move |s: &mut Settings| s.autostart_hidden = on),
            }
        });
        row(&grid, line, label, &control);
        line += 1;
    }

    grid
}

fn section_header(label: &str) -> gtk4::Label {
    let header = gtk4::Label::new(Some(label));
    header.set_xalign(0.0);
    header.set_margin_top(12);
    header.set_margin_start(12);
    header.set_margin_end(12);
    header.add_css_class("heading");
    header
}

#[allow(clippy::too_many_arguments)]
fn appearance_page(
    ui: &Ui,
    state: &Rc<RefCell<Settings>>,
    edit: &Edit,
    theme_names: &[String],
    colors_expanded: &Rc<Cell<bool>>,
    footer_status: &gtk4::Label,
    failed: &Rc<Cell<bool>>,
    rebuild: &Rc<dyn Fn()>,
) -> gtk4::Box {
    let page = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    page.append(&section_header(text("Color scheme", "Цветовая схема")));
    page.append(&color_scheme_page(
        ui,
        state,
        edit,
        theme_names,
        colors_expanded,
        footer_status,
        failed,
        rebuild,
    ));
    page.append(&section_header(text("Global font", "Общий шрифт")));
    page.append(&font_page(&state.borrow(), edit));
    page.append(&section_header(text(
        "Terminal appearance",
        "Оформление терминала",
    )));
    page.append(&visual_page(&state.borrow(), edit));
    page.append(&section_header(text(
        "Initial window size",
        "Начальный размер окна",
    )));
    page.append(&window_grid_page(state.borrow().initial_window_grid, edit));
    page
}

fn window_grid_page(initial: Option<WindowGrid>, edit: &Edit) -> gtk4::Grid {
    let grid = grid();
    let value = Rc::new(Cell::new(initial.unwrap_or_default()));
    let enabled = switch(initial.is_some(), {
        let edit = Rc::clone(edit);
        let value = Rc::clone(&value);
        move |on| {
            let next = on.then(|| value.get());
            edit(&move |s| s.initial_window_grid = next);
        }
    });
    row(
        &grid,
        0,
        text("Set size for new windows", "Задавать размер новых окон"),
        &enabled,
    );

    for (line, label, range, columns) in [
        (1, text("Columns", "Столбцы"), WindowGrid::COLUMNS, true),
        (2, text("Rows", "Строки"), WindowGrid::ROWS, false),
    ] {
        let count = if columns {
            value.get().columns
        } else {
            value.get().rows
        };
        let field = spin(
            f64::from(*range.start()),
            f64::from(*range.end()),
            1.0,
            f64::from(count),
            {
                let edit = Rc::clone(edit);
                let value = Rc::clone(&value);
                move |count| {
                    let mut next = value.get();
                    if columns {
                        next.columns = count.round() as u16;
                    } else {
                        next.rows = count.round() as u16;
                    }
                    value.set(next);
                    edit(&move |s| {
                        if s.initial_window_grid.is_some() {
                            s.initial_window_grid = Some(next);
                        }
                    });
                }
            },
        );
        field.set_numeric(true);
        field.set_snap_to_ticks(true);
        enabled
            .bind_property("active", &field, "sensitive")
            .sync_create()
            .build();
        row(&grid, line, label, &field);
    }
    grid
}

#[allow(clippy::too_many_arguments)]
fn color_scheme_page(
    ui: &Ui,
    state: &Rc<RefCell<Settings>>,
    edit: &Edit,
    theme_names: &[String],
    colors_expanded: &Rc<Cell<bool>>,
    footer_status: &gtk4::Label,
    failed: &Rc<Cell<bool>>,
    rebuild: &Rc<dyn Fn()>,
) -> gtk4::Box {
    let settings = state.borrow().clone();
    let container = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    let grid = grid();

    let colours_slot = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let fill_colours: Rc<dyn Fn(&str)> = {
        let ui = ui.clone();
        let edit = Rc::clone(edit);
        let colors_expanded = Rc::clone(colors_expanded);
        let footer_status = footer_status.downgrade();
        let failed = Rc::clone(failed);
        let rebuild = Rc::clone(rebuild);
        let colours_slot = colours_slot.downgrade();
        Rc::new(move |theme_name: &str| {
            let Some(colours_slot) = colours_slot.upgrade() else {
                return;
            };
            let Some(footer_status) = footer_status.upgrade() else {
                return;
            };
            if let Some(root) = colours_slot.root() {
                if root
                    .focus()
                    .is_some_and(|focus| focus.is_ancestor(&colours_slot))
                {
                    root.set_focus(None::<&gtk4::Widget>);
                }
            }
            let was_sensitive = colours_slot.is_sensitive();
            colours_slot.set_sensitive(false);
            while let Some(child) = colours_slot.first_child() {
                colours_slot.remove(&child);
            }
            let block = colours_block(
                &ui,
                &edit,
                theme_name,
                &colors_expanded,
                &footer_status,
                &failed,
                &rebuild,
            );
            block.set_margin_start(12);
            block.set_margin_end(12);
            colours_slot.append(&block);
            colours_slot.set_sensitive(was_sensitive);
        })
    };

    let theme_refs: Vec<&str> = theme_names.iter().map(String::as_str).collect();
    let theme_index =
        korterm_render::theme_name_index(theme_names.iter().map(String::as_str), &settings.theme)
            .unwrap_or(0) as u32;
    let theme_dropdown = gtk4::DropDown::from_strings(&theme_refs);
    theme_dropdown.set_selected(theme_index);
    theme_dropdown.connect_selected_notify({
        let edit = Rc::clone(edit);
        let state = Rc::clone(state);
        let names = theme_names.to_vec();
        let fill_colours = Rc::clone(&fill_colours);
        move |dropdown| {
            let Some(chosen) = names.get(dropdown.selected() as usize).cloned() else {
                return;
            };
            if chosen == state.borrow().theme {
                return;
            }
            let selected_name = chosen.clone();
            edit(&move |s: &mut Settings| s.theme = selected_name.clone());
            let active_theme = state.borrow().theme.clone();
            if active_theme != chosen {
                if let Some(previous) = korterm_render::theme_name_index(
                    names.iter().map(String::as_str),
                    &active_theme,
                ) {
                    dropdown.set_selected(previous as u32);
                }
            }
            fill_colours(&active_theme);
        }
    });
    theme_dropdown.set_hexpand(true);
    row(
        &grid,
        0,
        text("Color scheme", "Цветовая схема"),
        &theme_dropdown,
    );

    let adaptation = switch(settings.adapt_extended_colors, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s: &mut Settings| s.adapt_extended_colors = on)
    });
    crate::chrome::set_tooltip(
        &adaptation,
        text(
            "Adapt indexed colors 16–255 to the theme. Explicit RGB colors and application overrides stay unchanged.",
            "Адаптировать индексированные цвета 16–255 к теме. Явные RGB-цвета и переопределения приложений не меняются.",
        ),
    );
    row(
        &grid,
        1,
        text(
            "Match extended palette to theme",
            "Согласовывать расширенную палитру с темой",
        ),
        &adaptation,
    );

    container.append(&grid);
    fill_colours(&settings.theme);
    container.append(&colours_slot);
    container
}

fn visual_page(settings: &Settings, edit: &Edit) -> gtk4::Grid {
    let grid = grid();
    let mut line = 0;

    let interface_scale = spin(75.0, 200.0, 5.0, f64::from(settings.interface_scale), {
        let edit = Rc::clone(edit);
        move |value| edit(&move |s: &mut Settings| s.interface_scale = value as u32)
    });
    row(
        &grid,
        line,
        text("Interface text scale (%)", "Масштаб текста интерфейса (%)"),
        &interface_scale,
    );
    line += 1;

    let cursor = choice(
        &[
            text("Block", "Блок"),
            text("Bar", "Черта"),
            text("Underline", "Подчёркивание"),
        ],
        match settings.cursor_style {
            crate::settings::CursorStyle::Block => 0,
            crate::settings::CursorStyle::Bar => 1,
            crate::settings::CursorStyle::Underline => 2,
        },
        {
            let edit = Rc::clone(edit);
            move |index| {
                let style = match index {
                    1 => crate::settings::CursorStyle::Bar,
                    2 => crate::settings::CursorStyle::Underline,
                    _ => crate::settings::CursorStyle::Block,
                };
                edit(&move |s: &mut Settings| s.cursor_style = style)
            }
        },
    );
    row(&grid, line, text("Cursor style", "Форма курсора"), &cursor);
    line += 1;

    let interface = choice(
        &[
            text("Desktop theme (GTK)", "Тема рабочего стола (GTK)"),
            text("Terminal color scheme", "Цветовая схема терминала"),
        ],
        match settings.interface_colors {
            crate::settings::InterfaceColors::Gtk => 0,
            crate::settings::InterfaceColors::Terminal => 1,
        },
        {
            let edit = Rc::clone(edit);
            move |index| {
                let mode = match index {
                    1 => crate::settings::InterfaceColors::Terminal,
                    _ => crate::settings::InterfaceColors::Gtk,
                };
                edit(&move |s: &mut Settings| s.interface_colors = mode)
            }
        },
    );
    row(
        &grid,
        line,
        text("Interface colors", "Цвета интерфейса"),
        &interface,
    );
    line += 1;

    let native_frame_label = text(
        "Use native window frame",
        "Использовать нативную рамку окна",
    );
    let native_frame = switch(settings.native_window_frame, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s: &mut Settings| s.native_window_frame = on)
    });
    native_frame.update_property(&[gtk4::accessible::Property::Label(native_frame_label)]);
    crate::chrome::set_tooltip(
        &native_frame,
        text(
            "Show the system window border and titlebar instead of KorTerm's custom window frame.",
            "Показывать системную рамку и заголовок окна вместо собственной рамки KorTerm.",
        ),
    );
    row(&grid, line, native_frame_label, &native_frame);
    line += 1;
    let native_frame_note = gtk4::Label::new(Some(text(
        "Takes effect for new windows and dialogs, or after restarting KorTerm.",
        "Вступает в силу для новых окон и диалогов или после перезапуска KorTerm.",
    )));
    native_frame_note.set_xalign(0.0);
    native_frame_note.set_wrap(true);
    native_frame_note.add_css_class("dim-label");
    grid.attach(&native_frame_note, 0, line, 2, 1);
    line += 1;

    let blinking = switch(settings.cursor_style_blink, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s: &mut Settings| s.cursor_style_blink = on)
    });
    row(
        &grid,
        line,
        text("Blinking cursor", "Мигающий курсор"),
        &blinking,
    );
    line += 1;

    let blink_interval = spin(
        100.0,
        2000.0,
        50.0,
        f64::from(settings.cursor_blink_interval),
        {
            let edit = Rc::clone(edit);
            move |value| edit(&move |s: &mut Settings| s.cursor_blink_interval = value as u32)
        },
    );
    row(
        &grid,
        line,
        text(
            "Cursor blink half-period (ms)",
            "Полупериод мигания курсора (мс)",
        ),
        &blink_interval,
    );
    line += 1;

    let scrollbar = switch(settings.scrollbar, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s: &mut Settings| s.scrollbar = on)
    });
    row(
        &grid,
        line,
        text("Scrollbar in panes", "Полоса прокрутки в панелях"),
        &scrollbar,
    );
    line += 1;

    let padding = spin(0.0, 64.0, 1.0, f64::from(settings.padding), {
        let edit = Rc::clone(edit);
        move |value| edit(&move |s: &mut Settings| s.padding = value as u32)
    });
    row(
        &grid,
        line,
        text(
            "Padding around the text (px)",
            "Отступ вокруг текста (пикс.)",
        ),
        &padding,
    );
    line += 1;

    let divider_width = spin(1.0, 16.0, 1.0, f64::from(settings.split_divider_width), {
        let edit = Rc::clone(edit);
        move |value| edit(&move |s: &mut Settings| s.split_divider_width = value as f32)
    });
    row(
        &grid,
        line,
        text(
            "Divider width between panes (px)",
            "Ширина разделителя панелей (пикс.)",
        ),
        &divider_width,
    );
    line += 1;

    let divider_color = entry(&settings.split_divider_color, {
        let edit = Rc::clone(edit);
        move |value| {
            let value = value.trim().to_string();
            edit(&move |s: &mut Settings| s.split_divider_color = value.clone())
        }
    });
    divider_color.set_placeholder_text(Some("#rrggbb"));
    row(
        &grid,
        line,
        text("Divider color", "Цвет разделителя"),
        &divider_color,
    );
    line += 1;

    let tab_title = entry(&settings.tab_title, {
        let edit = Rc::clone(edit);
        move |value| {
            let value = value.trim().to_string();
            edit(&move |s: &mut Settings| s.tab_title = value.clone())
        }
    });
    tab_title.set_placeholder_text(Some("{title}"));
    crate::chrome::set_tooltip(
        &tab_title,
        text(
            "Placeholders: {title} shell title, {cwd} directory, {cwd-name} its last component, {user}, {host}",
            "Подстановки: {title} — заголовок оболочки, {cwd} — каталог, {cwd-name} — его последний компонент, {user}, {host}",
        ),
    );
    row(
        &grid,
        line,
        text("Tab title", "Заголовок вкладки"),
        &tab_title,
    );
    let label = text(
        "Hide tab bar when only one tab is open",
        "Скрывать панель при одной вкладке",
    );
    let hide = switch(settings.hide_single_tab_bar, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s| s.hide_single_tab_bar = on)
    });
    hide.update_property(&[gtk4::accessible::Property::Label(label)]);
    row(&grid, line + 1, label, &hide);

    grid
}

fn font_page(settings: &Settings, edit: &Edit) -> gtk4::Grid {
    let grid = grid();
    let family = entry(&settings.font.family, {
        let edit = Rc::clone(edit);
        move |value| edit(&|s: &mut Settings| s.font.family = value.clone())
    });
    row(&grid, 0, text("Font family", "Гарнитура шрифта"), &family);
    let size = spin(4.0, 72.0, 0.5, f64::from(settings.font.size), {
        let edit = Rc::clone(edit);
        move |value| edit(&|s: &mut Settings| s.font.size = value as f32)
    });
    row(&grid, 1, text("Size (points)", "Размер (пункты)"), &size);

    let line = spin(-10.0, 40.0, 1.0, f64::from(settings.font.line_spacing), {
        let edit = Rc::clone(edit);
        move |value| edit(&|s: &mut Settings| s.font.line_spacing = value as f32)
    });
    row(
        &grid,
        2,
        text(
            "Extra line spacing (px)",
            "Дополнительный интервал между строками (пикс.)",
        ),
        &line,
    );

    let letter = spin(-5.0, 20.0, 1.0, f64::from(settings.font.letter_spacing), {
        let edit = Rc::clone(edit);
        move |value| edit(&|s: &mut Settings| s.font.letter_spacing = value as f32)
    });
    row(
        &grid,
        3,
        text(
            "Extra letter spacing (px)",
            "Дополнительный межбуквенный интервал (пикс.)",
        ),
        &letter,
    );
    grid
}

fn session_grid(settings: &Settings, edit: &Edit) -> gtk4::Grid {
    let grid = grid();
    let command_error = gtk4::Label::new(None);
    command_error.add_css_class("error");
    command_error.set_xalign(0.0);
    command_error.set_wrap(true);
    command_error.set_visible(false);
    let command = entry(
        &format_profile_command(settings.command.as_deref().unwrap_or(&[])),
        {
            let edit = Rc::clone(edit);
            let error = command_error.clone();
            move |value| {
                let argv = match parse_profile_command(&value) {
                    Ok(argv) => {
                        error.set_visible(false);
                        argv
                    }
                    Err(reason) => {
                        error.set_label(&reason);
                        error.set_visible(true);
                        return;
                    }
                };
                edit(&move |s: &mut Settings| {
                    s.command = (!argv.is_empty()).then(|| argv.clone());
                });
            }
        },
    );
    command.set_placeholder_text(Some(text(
        "empty uses $SHELL",
        "пустое поле использует $SHELL",
    )));
    let command_field = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    command_field.append(&command);
    command_field.append(&command_error);
    row(&grid, 0, text("Command", "Команда"), &command_field);

    let directory = entry(
        &settings
            .working_directory
            .as_ref()
            .map(|directory| directory.display().to_string())
            .unwrap_or_default(),
        {
            let edit = Rc::clone(edit);
            move |value| {
                let directory = value.trim().to_string();
                edit(&move |s: &mut Settings| {
                    s.working_directory =
                        (!directory.is_empty()).then(|| std::path::PathBuf::from(&directory));
                });
            }
        },
    );
    directory.set_placeholder_text(Some(text(
        "absolute path; empty uses the current directory",
        "абсолютный путь; пустое поле использует текущий каталог",
    )));
    row(
        &grid,
        1,
        text("Working directory", "Рабочий каталог"),
        &directory,
    );

    let scrollback = spin(
        0.0,
        100_000.0,
        1000.0,
        settings.resolved_scrollback() as f64,
        {
            let edit = Rc::clone(edit);
            move |value| edit(&move |s: &mut Settings| s.scrollback_lines = Some(value as usize))
        },
    );
    row(
        &grid,
        2,
        text("Scrollback lines", "Строк в истории"),
        &scrollback,
    );

    let protect_scrollback = switch(settings.protect_scrollback, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s: &mut Settings| s.protect_scrollback = on)
    });
    crate::chrome::set_tooltip(
        &protect_scrollback,
        text(
            "Ignore CSI 3 J (e.g. from clear) so programs cannot erase scrollback history. Use Clear scrollback to erase it yourself.",
            "Игнорировать CSI 3 J (например, от clear), чтобы программы не стирали историю прокрутки. Очистить её вручную можно командой «Очистить историю».",
        ),
    );
    row(
        &grid,
        3,
        text("Protect scrollback from clear", "Защищать историю от clear"),
        &protect_scrollback,
    );
    grid
}

fn behaviour_page(settings: &Settings, edit: &Edit) -> gtk4::Box {
    let page = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    page.append(&section_header(text("Session", "Сеанс")));
    page.append(&session_grid(settings, edit));
    page.append(&section_header(text("Behavior", "Поведение")));

    let grid = grid();
    let mut line = 0;
    let copy = choice(
        &[
            text("Off", "Выкл."),
            text("Clipboard", "Буфер обмена"),
            text("Primary selection", "Основное выделение"),
        ],
        match settings.copy_on_select {
            crate::settings::CopyOnSelect::Off => 0,
            crate::settings::CopyOnSelect::Clipboard => 1,
            crate::settings::CopyOnSelect::Primary => 2,
        },
        {
            let edit = Rc::clone(edit);
            move |index| {
                let selected = match index {
                    1 => crate::settings::CopyOnSelect::Clipboard,
                    2 => crate::settings::CopyOnSelect::Primary,
                    _ => crate::settings::CopyOnSelect::Off,
                };
                edit(&move |s: &mut Settings| s.copy_on_select = selected)
            }
        },
    );
    row(
        &grid,
        line,
        text("Copy on select", "Копировать при выделении"),
        &copy,
    );
    line += 1;

    let word_chars = entry(&settings.selection_word_chars, {
        let edit = Rc::clone(edit);
        move |value| edit(&move |s: &mut Settings| s.selection_word_chars = value.clone())
    });
    crate::chrome::set_tooltip(
        &word_chars,
        text(
            "Every character here ends a word on double-click. A space counts, so keep it if needed.",
            "Каждый символ здесь завершает слово при двойном щелчке. Пробел тоже считается, оставьте его при необходимости.",
        ),
    );
    row(
        &grid,
        line,
        text(
            "Word separators for double-click",
            "Разделители слов при двойном щелчке",
        ),
        &word_chars,
    );
    line += 1;

    for (label, value, field) in [
        (
            text(
                "Confirm closing multiple sessions or active SSH",
                "Подтверждать закрытие нескольких сеансов или активного SSH",
            ),
            settings.confirm_close,
            Field::ConfirmClose,
        ),
        (
            text(
                "Double-click empty tab-bar space to open a new tab",
                "Двойной щелчок по пустому месту панели открывает новую вкладку",
            ),
            settings.double_click_empty_tab_bar_new_tab,
            Field::DoubleClickEmptyTabBarNewTab,
        ),
        (
            text(
                "Middle-click a tab to close it",
                "Закрывать вкладку щелчком средней кнопки",
            ),
            settings.middle_click_tab_close,
            Field::MiddleClickTabClose,
        ),
        (
            text("Ctrl+click opens links", "Ctrl+щелчок открывает ссылки"),
            settings.link_url,
            Field::Link,
        ),
        (
            text("Hide pointer while typing", "Скрывать указатель при вводе"),
            settings.mouse_hide_while_typing,
            Field::Hide,
        ),
        (
            text(
                "Trim trailing spaces when copying",
                "Удалять конечные пробелы при копировании",
            ),
            settings.clipboard_trim_trailing_spaces,
            Field::Trim,
        ),
        (
            text(
                "Review multi-line paste first",
                "Проверять многострочную вставку перед выполнением",
            ),
            settings.paste_confirm,
            Field::PasteConfirm,
        ),
    ] {
        let control = switch(value, {
            let edit = Rc::clone(edit);
            move |on| match field {
                Field::ConfirmClose => edit(&move |s: &mut Settings| s.confirm_close = on),
                Field::DoubleClickEmptyTabBarNewTab => {
                    edit(&move |s: &mut Settings| s.double_click_empty_tab_bar_new_tab = on)
                }
                Field::MiddleClickTabClose => {
                    edit(&move |s: &mut Settings| s.middle_click_tab_close = on)
                }
                Field::Link => edit(&move |s: &mut Settings| s.link_url = on),
                Field::Hide => edit(&move |s: &mut Settings| s.mouse_hide_while_typing = on),
                Field::Trim => edit(&move |s: &mut Settings| s.clipboard_trim_trailing_spaces = on),
                Field::PasteConfirm => edit(&move |s: &mut Settings| s.paste_confirm = on),
            }
        });
        row(&grid, line, label, &control);
        line += 1;
    }

    let scroll = switch(settings.scroll_on_keystroke, {
        let edit = Rc::clone(edit);
        move |on| edit(&move |s: &mut Settings| s.scroll_on_keystroke = on)
    });
    row(
        &grid,
        line,
        text(
            "Scroll to the bottom when typing",
            "Прокручивать вниз при вводе",
        ),
        &scroll,
    );
    line += 1;

    let bell = choice(
        &[text("None", "Нет"), text("Audible", "Звуковой")],
        match settings.bell {
            crate::settings::BellStyle::None => 0,
            crate::settings::BellStyle::Audible => 1,
        },
        {
            let edit = Rc::clone(edit);
            move |index| {
                let style = if index == 0 {
                    crate::settings::BellStyle::None
                } else {
                    crate::settings::BellStyle::Audible
                };
                edit(&move |s: &mut Settings| s.bell = style)
            }
        },
    );
    row(
        &grid,
        line,
        text("Terminal bell", "Сигнал терминала"),
        &bell,
    );
    page.append(&grid);
    page
}

/// Which boolean setting a switch changes.
#[derive(Clone, Copy)]
enum Field {
    ConfirmClose,
    DoubleClickEmptyTabBarNewTab,
    MiddleClickTabClose,
    Link,
    Hide,
    Trim,
    PasteConfirm,
}

pub(crate) fn grid() -> gtk4::Grid {
    gtk4::Grid::builder()
        .row_spacing(8)
        .column_spacing(12)
        .margin_top(12)
        .margin_start(12)
        .margin_end(12)
        .build()
}

pub(crate) fn row(grid: &gtk4::Grid, line: i32, label: &str, field: &impl IsA<gtk4::Widget>) {
    let caption = gtk4::Label::new(Some(label));
    caption.set_xalign(0.0);
    caption.set_wrap(true);
    caption.set_hexpand(true);
    if field.as_ref().is::<gtk4::Switch>() || field.as_ref().is::<gtk4::DropDown>() {
        field
            .as_ref()
            .update_relation(&[gtk4::accessible::Relation::LabelledBy(&[
                caption.upcast_ref()
            ])]);
    }
    grid.attach(&caption, 0, line, 1, 1);
    grid.attach(field, 1, line, 1, 1);
}

/// A text field that reports its text when Enter is pressed or the field loses focus.
pub(crate) fn entry(text: &str, on_commit: impl Fn(String) + Clone + 'static) -> gtk4::Entry {
    let entry = gtk4::Entry::new();
    entry.set_text(text);
    entry.set_hexpand(true);
    let submitted = Rc::new(RefCell::new(text.to_string()));
    let commit = Rc::new(move |entry: &gtk4::Entry| {
        let value = entry.text().to_string();
        if *submitted.borrow() == value {
            return;
        }
        *submitted.borrow_mut() = value.clone();
        on_commit(value);
    });
    {
        let commit = commit.clone();
        entry.connect_activate(move |entry| commit(entry));
    }
    let focus = gtk4::EventControllerFocus::new();
    {
        let entry = entry.clone();
        focus.connect_leave(move |_| commit(&entry));
    }
    entry.add_controller(focus);
    entry
}

fn format_profile_command(command: &[String]) -> String {
    command
        .iter()
        .map(|arg| glib::shell_quote(arg).to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_profile_command(value: &str) -> Result<Vec<String>, String> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    glib::shell_parse_argv(value)
        .map(|args| {
            args.into_iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        })
        .map_err(|error| error.to_string())
}

fn spin(
    lo: f64,
    hi: f64,
    step: f64,
    value: f64,
    on_change: impl Fn(f64) + 'static,
) -> gtk4::SpinButton {
    let spin = gtk4::SpinButton::with_range(lo, hi, step);
    spin.set_value(value);
    spin.connect_value_changed(move |spin| on_change(spin.value()));
    spin
}

fn choice(options: &[&str], selected: u32, on_change: impl Fn(u32) + 'static) -> gtk4::DropDown {
    let dropdown = gtk4::DropDown::from_strings(options);
    dropdown.set_selected(selected);
    dropdown.connect_selected_notify(move |dropdown| on_change(dropdown.selected()));
    dropdown
}

fn settings_path_label(path: &str) -> gtk4::Label {
    let label = gtk4::Label::new(Some(path));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    label.set_selectable(false);
    label.set_focusable(false);
    label.set_hexpand(true);
    label
}

pub(crate) fn switch(on: bool, on_change: impl Fn(bool) + 'static) -> gtk4::Switch {
    let switch = gtk4::Switch::new();
    switch.set_active(on);
    switch.set_halign(gtk4::Align::Start);
    switch.set_valign(gtk4::Align::Center);
    switch.connect_active_notify(move |switch| on_change(switch.is_active()));
    switch
}

fn build_profile_choices(
    config_dir: Option<&std::path::Path>,
    active: &crate::profiles::ActiveProfile,
) -> (Vec<String>, Vec<crate::profiles::ProfileTarget>, usize) {
    let mut labels = Vec::new();
    let mut targets = Vec::new();
    if let Some(dir) = config_dir {
        for name in crate::profiles::list_profiles(dir) {
            labels.push(name.clone());
            targets.push(crate::profiles::ProfileTarget::Named(name));
        }
    } else {
        let default_name = crate::profiles::DEFAULT_PROFILE.to_string();
        labels.push(default_name.clone());
        targets.push(crate::profiles::ProfileTarget::Named(default_name));
    }
    if matches!(active.target, crate::profiles::ProfileTarget::File(_)) {
        labels.push(format!(
            "{} ({})",
            active.display_name(),
            text("file", "файл")
        ));
        targets.push(active.target.clone());
    }
    let selected = targets
        .iter()
        .position(|target| target == &active.target)
        .unwrap_or(0);
    (labels, targets, selected)
}

fn activate_profile_target(
    ui: &Ui,
    state: &Rc<RefCell<Settings>>,
    status: &gtk4::Label,
    failed: &Rc<Cell<bool>>,
    rebuild: &Rc<dyn Fn()>,
    target: crate::profiles::ProfileTarget,
) -> Result<(), ()> {
    let config_dir = crate::settings::config_dir();
    let (path, mut loaded, extra) =
        match crate::profiles::load_target(config_dir.as_deref(), &target) {
            Ok(loaded) => loaded,
            Err(err) => {
                failed.set(true);
                status.set_label(&format!(
                    "{}: {err}",
                    text("Profile not loaded", "Профиль не загружен")
                ));
                return Err(());
            }
        };

    let explicit_cli = ui.active_profile.borrow().explicit_cli;
    let isolate_external_file =
        explicit_cli && matches!(target, crate::profiles::ProfileTarget::File(_));

    let mut themes = ui.terminal.borrow().themes.clone();
    let mut written_themes = match loaded.migrate_legacy_colors(&mut themes) {
        Ok(written) => written,
        Err(err) => {
            failed.set(true);
            status.set_label(&format!(
                "{}: {err}",
                text("Profile not loaded", "Профиль не загружен")
            ));
            return Err(());
        }
    };
    if !extra.is_empty() && !isolate_external_file {
        if let Some(dir) = &config_dir {
            written_themes.extend(crate::profiles::materialize_legacy_profiles(
                dir,
                extra,
                &mut themes,
            ));
        }
    }
    let saved_themes = (!written_themes.is_empty()).then(|| ui.snapshot_themes_everywhere());
    ui.merge_themes_everywhere(&written_themes);

    let previous_language = ui.terminal.borrow().settings.language;
    if let Err(err) = ui.apply_settings_everywhere(loaded.clone()) {
        if let Some(previous) = saved_themes {
            ui.restore_themes_everywhere(previous);
        }
        failed.set(true);
        status.set_label(&format!("{}: {err}", text("Not applied", "Не применено")));
        return Err(());
    }
    if !isolate_external_file {
        if let Some(themes_dir) = config_dir.as_ref().map(|dir| dir.join("themes")) {
            for theme in &written_themes {
                if let Err(err) = crate::themes::write_user_theme(&themes_dir, theme) {
                    eprintln!(
                        "korterm: {} {:?}: {err}",
                        text("cannot write theme", "не удалось записать тему"),
                        theme.name
                    );
                }
            }
        }
    }
    let new_active = crate::profiles::ActiveProfile {
        target: target.clone(),
        path,
        explicit_cli,
    };
    let display = new_active.display_name();
    *ui.active_profile.borrow_mut() = new_active;
    ui.tray_manager.set_profile_name(&display);
    *state.borrow_mut() = loaded.clone();

    failed.set(false);
    let msg = if loaded.language != previous_language {
        if crate::i18n::is_russian() {
            format!("Активирован профиль «{display}»; язык изменится после перезапуска")
        } else {
            format!("Switched to profile “{display}”; language changes after restart")
        }
    } else if explicit_cli {
        if crate::i18n::is_russian() {
            format!("Активирован профиль «{display}» для этого экземпляра")
        } else {
            format!("Switched to profile “{display}” for this instance")
        }
    } else if crate::i18n::is_russian() {
        format!("Активирован профиль «{display}»")
    } else {
        format!("Switched to profile “{display}”")
    };
    status.set_label(&msg);

    schedule_rebuild(rebuild);
    Ok(())
}

/// Manages global configuration profiles: switches between profiles in real time, creates new
/// profiles, resets the active profile, or deletes named profiles other than Default.
fn profiles_page(
    ui: &Ui,
    state: &Rc<RefCell<Settings>>,
    edit: &Edit,
    status: &gtk4::Label,
    failed: &Rc<Cell<bool>>,
    rebuild: &Rc<dyn Fn()>,
) -> gtk4::Box {
    let page = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let intro = gtk4::Label::new(Some(text(
        "Each profile stores a complete set of settings. Themes, SSH hosts, quick commands, AI configuration, and recordings remain shared.",
        "Каждый профиль хранит полный набор настроек. Темы, SSH-узлы, быстрые команды, настройки AI и записи остаются общими.",
    )));
    intro.set_xalign(0.0);
    intro.set_wrap(true);
    intro.set_margin_top(12);
    intro.set_margin_start(12);
    intro.set_margin_end(12);
    page.append(&intro);

    let config_dir = crate::settings::config_dir();
    let active = ui.active_profile.borrow().clone();

    page.append(&section_header(text("Active profile", "Активный профиль")));
    let active_grid = grid();
    let (labels, targets, selected_index) = build_profile_choices(config_dir.as_deref(), &active);
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let profile_list = gtk4::DropDown::from_strings(&label_refs);
    profile_list.set_selected(selected_index as u32);
    profile_list.set_hexpand(true);
    {
        let ui = ui.clone();
        let state = Rc::clone(state);
        let status = status.clone();
        let failed = Rc::clone(failed);
        let rebuild = Rc::clone(rebuild);
        let reverting = Cell::new(false);
        profile_list.connect_selected_notify(move |dropdown| {
            if reverting.get() {
                return;
            }
            let Some(chosen) = targets.get(dropdown.selected() as usize).cloned() else {
                return;
            };
            if chosen == ui.active_profile.borrow().target {
                return;
            }
            if activate_profile_target(&ui, &state, &status, &failed, &rebuild, chosen).is_err() {
                reverting.set(true);
                dropdown.set_selected(selected_index as u32);
                reverting.set(false);
            }
        });
    }
    row(&active_grid, 0, text("Profile", "Профиль"), &profile_list);

    let path_text = active.path.as_ref().map_or_else(
        || text("Unavailable", "Недоступен").to_string(),
        |path| path.display().to_string(),
    );
    let path_label = settings_path_label(&path_text);
    row(
        &active_grid,
        1,
        text("Settings file", "Файл настроек"),
        &path_label,
    );
    page.append(&active_grid);

    if let Some(dir) = config_dir.clone() {
        let names = crate::profiles::list_profiles(&dir);
        let refs: Vec<_> = names.iter().map(String::as_str).collect();
        let startup = gtk4::DropDown::from_strings(&refs);
        let saved = crate::profiles::startup_profile_name(&dir);
        let previous = Cell::new(names.iter().position(|name| *name == saved).unwrap_or(0) as u32);
        startup.set_selected(previous.get());
        startup.set_hexpand(true);
        let status = status.clone();
        let failed = Rc::clone(failed);
        startup.connect_selected_notify(move |dropdown| {
            let index = dropdown.selected();
            if index == previous.get() {
                return;
            }
            let Some(name) = names.get(index as usize) else {
                return;
            };
            let target = crate::profiles::ProfileTarget::Named(name.clone());
            let result =
                crate::profiles::load_target(Some(&dir), &target).and_then(|(_, settings, _)| {
                    crate::profiles::set_startup_profile_name(&dir, name)?;
                    previous.set(index);
                    crate::autostart::sync(&settings).map_err(crate::settings::SettingsError::Read)
                });
            if let Err(err) = result {
                dropdown.set_selected(previous.get());
                failed.set(true);
                let message = if previous.get() == index {
                    text(
                        "Startup profile saved, but autostart was not updated",
                        "Профиль для запуска сохранён, но автозапуск не обновлён",
                    )
                } else {
                    text(
                        "Could not save startup profile",
                        "Не удалось сохранить профиль для запуска",
                    )
                };
                status.set_label(&format!("{message}: {err}"));
            } else {
                failed.set(false);
                status.set_label(text(
                    "Startup profile saved",
                    "Профиль для запуска сохранён",
                ));
            }
        });
        row(
            &active_grid,
            2,
            text("Profile at startup", "Профиль при запуске"),
            &startup,
        );
    }
    let startup_note = gtk4::Label::new(Some(text(
        "Switching the active profile does not change the startup profile. The --profile option overrides it for that launch.",
        "Переключение активного профиля не меняет профиль для запуска. Параметр --profile переопределяет его для конкретного запуска.",
    )));
    startup_note.set_xalign(0.0);
    startup_note.set_wrap(true);
    startup_note.set_margin_start(12);
    startup_note.set_margin_end(12);
    page.append(&startup_note);

    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    actions.set_margin_top(6);
    actions.set_margin_start(12);
    actions.set_margin_end(12);
    let reset_button =
        gtk4::Button::with_label(text("Reset to defaults", "Сбросить к стандартным"));
    {
        let edit = Rc::clone(edit);
        let rebuild = Rc::clone(rebuild);
        reset_button.connect_clicked(move |button| {
            let parent = button.root().and_downcast::<gtk4::Window>();
            let edit = Rc::clone(&edit);
            let rebuild = Rc::clone(&rebuild);
            crate::modal::confirm(
                parent.as_ref(),
                text(
                    "Reset current profile to defaults?",
                    "Сбросить текущий профиль к значениям по умолчанию?",
                ),
                text(
                    "All settings in the active profile will be replaced with defaults.",
                    "Все настройки активного профиля будут заменены стандартными значениями.",
                ),
                text("Cancel", "Отмена"),
                text("Reset", "Сбросить"),
                crate::modal::ConfirmStyle::Destructive,
                move |accepted| {
                    if accepted {
                        edit(&|settings: &mut Settings| *settings = Settings::default());
                        schedule_rebuild(&rebuild);
                    }
                },
            );
        });
    }
    actions.append(&reset_button);

    let deletable_name = match &active.target {
        crate::profiles::ProfileTarget::Named(name)
            if name != crate::profiles::DEFAULT_PROFILE && config_dir.is_some() =>
        {
            Some(name.clone())
        }
        _ => None,
    };
    let delete_button = gtk4::Button::with_label(text("Delete profile", "Удалить профиль"));
    delete_button.set_sensitive(deletable_name.is_some());
    if let (Some(dir), Some(name)) = (config_dir.clone(), deletable_name) {
        let ui = ui.clone();
        let state = Rc::clone(state);
        let status = status.clone();
        let failed = Rc::clone(failed);
        let rebuild = Rc::clone(rebuild);
        delete_button.connect_clicked(move |button| {
            let parent = button.root().and_downcast::<gtk4::Window>();
            let message = if crate::i18n::is_russian() {
                format!("Удалить профиль «{name}»?")
            } else {
                format!("Delete profile “{name}”?")
            };
            let dir = dir.clone();
            let name = name.clone();
            let ui = ui.clone();
            let state = Rc::clone(&state);
            let status = status.clone();
            let failed = Rc::clone(&failed);
            let rebuild = Rc::clone(&rebuild);
            crate::modal::confirm(
                parent.as_ref(),
                &message,
                text(
                    "Its configuration file will be removed and KorTerm will switch back to Default.",
                    "Файл его конфигурации будет удалён, а KorTerm переключится на профиль Default.",
                ),
                text("Cancel", "Отмена"),
                text("Delete", "Удалить"),
                crate::modal::ConfirmStyle::Destructive,
                move |accepted| {
                    if !accepted {
                        return;
                    }
                    let was_startup = crate::profiles::startup_profile_name(&dir) == name;
                    if let Err(err) = crate::profiles::delete_profile(&dir, &name) {
                        failed.set(true);
                        status.set_label(&format!(
                            "{}: {err}",
                            text("Profile not deleted", "Профиль не удалён")
                        ));
                        return;
                    }
                    let default_target = crate::profiles::ProfileTarget::Named(
                        crate::profiles::DEFAULT_PROFILE.to_string(),
                    );
                    let applied = activate_profile_target(&ui, &state, &status, &failed, &rebuild, default_target);
                    if was_startup && applied.is_ok() {
                        if let Err(err) = crate::autostart::sync(&state.borrow()) {
                            failed.set(true);
                            status.set_label(&format!("{}: {err}", text("Profile deleted, but autostart was not updated", "Профиль удалён, но автозапуск не обновлён")));
                        }
                    }
                },
            );
        });
    }
    actions.append(&delete_button);
    page.append(&actions);

    page.append(&section_header(text("New profile", "Новый профиль")));
    let create_grid = grid();
    let name_entry = gtk4::Entry::new();
    name_entry.set_hexpand(true);
    name_entry.set_placeholder_text(Some(text("e.g. Work", "например, Work")));
    row(&create_grid, 0, text("Name", "Имя"), &name_entry);

    let copy_switch = gtk4::Switch::new();
    copy_switch.set_active(true);
    copy_switch.set_halign(gtk4::Align::Start);
    copy_switch.set_valign(gtk4::Align::Center);
    let copy_label = text(
        "Copy settings from current profile",
        "Скопировать настройки из текущего профиля",
    );
    copy_switch.update_property(&[gtk4::accessible::Property::Label(copy_label)]);
    row(&create_grid, 1, copy_label, &copy_switch);

    let create_error = gtk4::Label::new(None);
    create_error.add_css_class("error");
    create_error.set_xalign(0.0);
    create_error.set_wrap(true);
    create_error.set_visible(false);
    create_grid.attach(&create_error, 0, 2, 2, 1);

    let create_button = gtk4::Button::with_label(text("Create profile", "Создать профиль"));
    create_button.set_halign(gtk4::Align::Start);
    create_button.set_sensitive(config_dir.is_some());
    create_grid.attach(&create_button, 0, 3, 2, 1);

    let do_create = {
        let name_entry = name_entry.clone();
        let copy_switch = copy_switch.clone();
        let create_error = create_error.clone();
        let ui = ui.clone();
        let state = Rc::clone(state);
        let status = status.clone();
        let failed = Rc::clone(failed);
        let rebuild = Rc::clone(rebuild);
        Rc::new(move || {
            let Some(dir) = config_dir.as_ref() else {
                create_error.set_label(text(
                    "Configuration directory is unavailable",
                    "Каталог конфигурации недоступен",
                ));
                create_error.set_visible(true);
                return;
            };
            let seed = if copy_switch.is_active() {
                state.borrow().clone()
            } else {
                Settings::default()
            };
            let created_name = match crate::profiles::create_profile(dir, &name_entry.text(), &seed)
            {
                Ok((name, _)) => {
                    create_error.set_visible(false);
                    name
                }
                Err(err) => {
                    create_error.set_label(&err.to_string());
                    create_error.set_visible(true);
                    return;
                }
            };
            let _ = activate_profile_target(
                &ui,
                &state,
                &status,
                &failed,
                &rebuild,
                crate::profiles::ProfileTarget::Named(created_name),
            );
        })
    };
    {
        let do_create = Rc::clone(&do_create);
        create_button.connect_clicked(move |_| do_create());
    }
    {
        let do_create = Rc::clone(&do_create);
        name_entry.connect_activate(move |_| do_create());
    }

    page.append(&create_grid);
    page
}

fn sync_fkey_bypass_style(button: &gtk4::Button, accel: &str, bypassed: bool) {
    if bypassed && crate::shortcut::is_function_key_accelerator(accel) {
        button.add_css_class("dim-label");
        button.set_tooltip_text(Some(text(
            "Ignored while \"Pass F1–F12 to terminal\" is enabled",
            "Игнорируется, пока включено «Передавать F1–F12 в терминал»",
        )));
    } else {
        button.remove_css_class("dim-label");
        button.set_tooltip_text(None);
    }
}

pub(crate) fn shortcut_buttons(
    state: &Rc<RefCell<Settings>>,
    edit: &Edit,
    name: &str,
    default: &str,
) -> (gtk4::Button, gtk4::Button) {
    let current = state_now(state, name, default);
    let button = gtk4::Button::with_label(&crate::shortcut::label_for(&current));
    button.set_hexpand(true);
    crate::chrome::attach_button_preview(&button, String::new());
    sync_fkey_bypass_style(
        &button,
        &current,
        state.borrow().pass_function_keys_to_terminal,
    );
    let capturing = Rc::new(Cell::new(false));
    {
        let capturing = Rc::clone(&capturing);
        button.connect_clicked(move |button| {
            capturing.set(true);
            button.set_label(text(
                "Press keys (Backspace: off, Esc: cancel)",
                "Нажмите клавиши (Backspace: выкл., Esc: отмена)",
            ));
            button.grab_focus();
        });
    }
    let keys = gtk4::EventControllerKey::new();
    {
        let state_cell = Rc::clone(state);
        let capturing = Rc::clone(&capturing);
        let button = button.clone();
        let edit = Rc::clone(edit);
        let name = name.to_string();
        let default = default.to_string();
        keys.connect_key_pressed(move |_, key, _, state| {
            if !capturing.get() {
                return glib::Propagation::Proceed;
            }
            if key == gtk4::gdk::Key::Escape {
                capturing.set(false);
                let shown = state_now(&state_cell, &name, &default);
                button.set_label(&crate::shortcut::label_for(&shown));
                sync_fkey_bypass_style(
                    &button,
                    &shown,
                    state_cell.borrow().pass_function_keys_to_terminal,
                );
                return glib::Propagation::Stop;
            }
            let mods = state & gtk4::accelerator_get_default_mod_mask();
            if key == gtk4::gdk::Key::BackSpace && mods.is_empty() {
                capturing.set(false);
                let name = name.clone();
                edit(&move |settings: &mut Settings| {
                    settings.shortcuts.insert(name.clone(), String::new());
                });
                button.set_label(&crate::shortcut::label_for(""));
                sync_fkey_bypass_style(&button, "", false);
                return glib::Propagation::Stop;
            }
            // A key alone is not a shortcut: it would stop reaching the program. Function keys
            // are the exception, since programs rarely need them and they are what such keys are for.
            if is_modifier(key) || (mods.is_empty() && !crate::shortcut::is_function_key(key)) {
                return glib::Propagation::Stop;
            }
            capturing.set(false);
            let accelerator = crate::shortcut::accelerator_for(key, state);
            let shown = crate::shortcut::label_for(&accelerator);
            let value = accelerator.clone();
            let name = name.clone();
            edit(&move |settings: &mut Settings| {
                settings.shortcuts.insert(name.clone(), value.clone());
            });
            button.set_label(&shown);
            sync_fkey_bypass_style(
                &button,
                &accelerator,
                state_cell.borrow().pass_function_keys_to_terminal,
            );
            glib::Propagation::Stop
        });
    }
    button.add_controller(keys);

    let reset = gtk4::Button::with_label(text("Reset", "Сбросить"));
    {
        let state_cell = Rc::clone(state);
        let edit = Rc::clone(edit);
        let name = name.to_string();
        let default = default.to_string();
        let button = button.clone();
        reset.connect_clicked(move |_| {
            let name = name.clone();
            edit(&move |settings: &mut Settings| {
                settings.shortcuts.remove(&name);
            });
            button.set_label(&crate::shortcut::label_for(&default));
            sync_fkey_bypass_style(
                &button,
                &default,
                state_cell.borrow().pass_function_keys_to_terminal,
            );
        });
    }
    (button, reset)
}

fn shortcut_label<'a>(name: &str, english: &'a str) -> &'a str {
    match name {
        "new-tab" => text(english, "Новая вкладка"),
        "close-tab" => text(english, "Закрыть вкладку"),
        "next-tab" => text(english, "Следующая вкладка"),
        "previous-tab" => text(english, "Предыдущая вкладка"),
        "split-side" => text(english, "Разделить по горизонтали"),
        "split-stack" => text(english, "Разделить по вертикали"),
        "close-pane" => text(english, "Закрыть панель"),
        "focus-pane-up" => text(english, "Фокус на панель выше внутри вкладки"),
        "focus-pane-down" => text(english, "Фокус на панель ниже внутри вкладки"),
        "focus-pane-left" => text(english, "Фокус на панель слева внутри вкладки"),
        "focus-pane-right" => text(english, "Фокус на панель справа внутри вкладки"),
        "focus-group-up" => text(english, "Группа вкладок выше"),
        "focus-group-down" => text(english, "Группа вкладок ниже"),
        "focus-group-left" => text(english, "Группа вкладок слева"),
        "focus-group-right" => text(english, "Группа вкладок справа"),
        "next-session" => text(english, "Следующий сеанс (рабочая область)"),
        "previous-session" => text(english, "Предыдущий сеанс (рабочая область)"),
        "next-split" => text(english, "Следующая панель внутри вкладки"),
        "previous-split" => text(english, "Предыдущая панель внутри вкладки"),
        "toggle-zoom" => text(english, "Развернуть или восстановить терминал"),
        "copy" => text(english, "Копировать"),
        "paste" => text(english, "Вставить"),
        "zoom-in" => text(english, "Увеличить масштаб"),
        "zoom-out" => text(english, "Уменьшить масштаб"),
        "zoom-reset" => text(english, "Сбросить масштаб"),
        "scroll-page-up" => text(english, "Прокрутить на страницу вверх"),
        "scroll-page-down" => text(english, "Прокрутить на страницу вниз"),
        "clear-scrollback" => text(english, "Очистить историю"),
        "new-window" => text(english, "Новое окно"),
        "find" => text(english, "Найти в терминале"),
        "find-next" => text(english, "Следующее совпадение"),
        "find-previous" => text(english, "Предыдущее совпадение"),

        "toggle-hosts" => text(english, "Показать или скрыть SSH-хосты"),
        "toggle-quick-bar" => text(english, "Показать или скрыть быстрые команды"),
        "quick-commands-list" => text(english, "Список быстрых команд"),
        "record-tab" => text(english, "Начать или остановить запись вкладки"),
        "toggle-ai-panel" => text(english, "Показать или скрыть AI-помощника"),
        "about" => text(english, "О Korvus Terminal"),
        _ => english,
    }
}

fn shortcuts_page(state: &Rc<RefCell<Settings>>, edit: &Edit) -> gtk4::Box {
    let options = grid();
    let buttons: Rc<RefCell<Vec<(String, String, gtk4::Button)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let pass_fkeys = switch(state.borrow().pass_function_keys_to_terminal, {
        let edit = Rc::clone(edit);
        let state = Rc::clone(state);
        let buttons = Rc::clone(&buttons);
        move |on| {
            edit(&move |s: &mut Settings| s.pass_function_keys_to_terminal = on);
            let bypassed = state.borrow().pass_function_keys_to_terminal;
            for (name, default, button) in buttons.borrow().iter() {
                let current = state_now(&state, name, default);
                sync_fkey_bypass_style(button, &current, bypassed);
            }
        }
    });
    crate::chrome::set_tooltip(
        &pass_fkeys,
        text(
            "Ignore KorTerm shortcuts on F1–F12 so function keys always reach terminal programs such as mc or htop.",
            "Отключает сочетания KorTerm на клавишах F1–F12, чтобы функциональные клавиши всегда передавались программам в терминале (например, mc или htop).",
        ),
    );
    row(
        &options,
        0,
        text("Pass F1–F12 to terminal", "Передавать F1–F12 в терминал"),
        &pass_fkeys,
    );

    let grid = grid();
    let mut rows = Vec::new();
    for (line, (_, name, label, defaults)) in crate::shortcut::ACTIONS.iter().enumerate() {
        let line = line as i32;
        let default = defaults.first().copied().unwrap_or("");
        let caption = gtk4::Label::new(Some(shortcut_label(name, label)));
        caption.set_xalign(0.0);
        caption.set_wrap(true);
        caption.set_hexpand(true);
        grid.attach(&caption, 0, line, 1, 1);
        let (button, reset) = shortcut_buttons(state, edit, name, default);
        rows.push(((*name).to_string(), default.to_string(), button.clone()));
        grid.attach(&button, 1, line, 1, 1);
        grid.attach(&reset, 2, line, 1, 1);
    }
    *buttons.borrow_mut() = rows;
    let hint = gtk4::Label::new(Some(text(
        "Shortcuts apply immediately. Backspace disables one; F-keys can be used alone. Conflicting bindings are not reported yet.",
        "Сочетания применяются сразу. Backspace отключает сочетание; F-клавиши можно использовать без модификаторов. Конфликты сочетаний пока не обнаруживаются.",
    )));
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    hint.set_width_chars(1);
    hint.set_max_width_chars(60);
    hint.set_margin_top(8);
    hint.set_margin_start(12);
    hint.set_margin_end(12);
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.append(&options);
    column.append(&grid);
    column.append(&hint);
    column
}

/// The accelerator a shortcut currently has: the user's value, or the default.
fn state_now(state: &Rc<RefCell<Settings>>, name: &str, default: &str) -> String {
    state
        .borrow()
        .shortcuts
        .get(name)
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

/// Keys that only change the modifier state. A shortcut needs a key that is not one of them.
fn is_modifier(key: gtk4::gdk::Key) -> bool {
    use gtk4::gdk::Key;
    matches!(
        key,
        Key::Caps_Lock
            | Key::Num_Lock
            | Key::Scroll_Lock
            | Key::Shift_L
            | Key::Shift_R
            | Key::Control_L
            | Key::Control_R
            | Key::Alt_L
            | Key::Alt_R
            | Key::Super_L
            | Key::Super_R
            | Key::Meta_L
            | Key::Meta_R
            | Key::ISO_Level3_Shift
    )
}

/// One colour a theme sets.
#[derive(Clone, Copy)]
enum Slot {
    Foreground,
    Background,
    Cursor,
    Ansi(usize),
    Selection,
    SelectionText,
    SearchMatch,
    SearchCurrent,
    ScrollTrack,
    ScrollThumb,
    ScrollHot,
    Divider,
}

/// The colours that are not ANSI, with their labels, in the order the editor shows them.
const SLOTS: [(Slot, &str, &str); 11] = [
    (Slot::Foreground, "Text", "Текст"),
    (Slot::Background, "Background", "Фон"),
    (Slot::Cursor, "Cursor", "Курсор"),
    (Slot::Selection, "Selection background", "Фон выделения"),
    (Slot::SelectionText, "Selection text", "Текст выделения"),
    (Slot::SearchMatch, "Search match", "Совпадение поиска"),
    (Slot::SearchCurrent, "Current match", "Текущее совпадение"),
    (
        Slot::ScrollTrack,
        "Scrollbar track",
        "Дорожка полосы прокрутки",
    ),
    (
        Slot::ScrollThumb,
        "Scrollbar thumb",
        "Ползунок полосы прокрутки",
    ),
    (
        Slot::ScrollHot,
        "Scrollbar thumb under pointer",
        "Ползунок полосы прокрутки под указателем",
    ),
    (Slot::Divider, "Pane divider", "Разделитель панелей"),
];

/// The colour a slot shows: the theme's own value, or the default the palette derives from it.
fn shown(theme: &Theme, slot: Slot) -> Rgb {
    let from_ansi = |c: alacritty_terminal::vte::ansi::Rgb| Rgb::new(c.r, c.g, c.b);
    let palette = Palette::from_theme(theme);
    match slot {
        Slot::Foreground => from_ansi(palette.foreground),
        Slot::Background => from_ansi(palette.background),
        Slot::Cursor => from_ansi(palette.cursor),
        Slot::Ansi(index) => theme.ansi[index],
        Slot::Selection => from_ansi(palette.selection_background.unwrap_or(palette.background)),
        Slot::SelectionText => {
            from_ansi(palette.selection_foreground.unwrap_or(palette.foreground))
        }
        Slot::SearchMatch => from_ansi(palette.search_match),
        Slot::SearchCurrent => from_ansi(palette.search_current),
        Slot::ScrollTrack => from_ansi(palette.scrollbar_track),
        Slot::ScrollThumb => from_ansi(palette.scrollbar_thumb),
        Slot::ScrollHot => from_ansi(palette.scrollbar_hot),
        Slot::Divider => from_ansi(palette.divider),
    }
}

fn set(theme: &mut Theme, slot: Slot, colour: Rgb) {
    let accents = &mut theme.accents;
    match slot {
        Slot::Foreground => theme.foreground = colour,
        Slot::Background => theme.background = colour,
        Slot::Cursor => theme.cursor = colour,
        Slot::Ansi(index) => theme.ansi[index] = colour,
        Slot::Selection => accents.selection_background = Some(colour),
        Slot::SelectionText => accents.selection_foreground = Some(colour),
        Slot::SearchMatch => accents.search_match = Some(colour),
        Slot::SearchCurrent => accents.search_current = Some(colour),
        Slot::ScrollTrack => accents.scrollbar_track = Some(colour),
        Slot::ScrollThumb => accents.scrollbar_thumb = Some(colour),
        Slot::ScrollHot => accents.scrollbar_hot = Some(colour),
        Slot::Divider => accents.divider = Some(colour),
    }
}

fn to_rgba(colour: Rgb) -> gtk4::gdk::RGBA {
    gtk4::gdk::RGBA::new(
        f32::from(colour.r) / 255.0,
        f32::from(colour.g) / 255.0,
        f32::from(colour.b) / 255.0,
        1.0,
    )
}

fn from_rgba(rgba: gtk4::gdk::RGBA) -> Rgb {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb {
        r: channel(rgba.red()),
        g: channel(rgba.green()),
        b: channel(rgba.blue()),
    }
}

/// A colour button; `on_change` runs when the user picks a different colour.
fn colour_button(colour: Rgb, on_change: impl Fn(Rgb) + 'static) -> gtk4::ColorDialogButton {
    let button = gtk4::ColorDialogButton::new(Some(gtk4::ColorDialog::new()));
    // Fixed size: the buttons must not stretch the page, which is scrolled.
    button.set_hexpand(false);
    button.set_halign(gtk4::Align::Start);
    button.set_size_request(48, 22);
    button.set_rgba(&to_rgba(colour));
    button.connect_rgba_notify(move |button| on_change(from_rgba(button.rgba())));
    button
}

fn is_builtin(name: &str) -> bool {
    Theme::builtin().iter().any(|theme| theme.name == name)
}

/// `base`, or `base 2`, `base 3`, … whichever no theme has yet.
fn free_name(ui: &Ui, base: &str) -> String {
    let mut name = base.to_string();
    let mut number = 2;
    while ui.theme_named(&name).is_some() {
        name = format!("{base} {number}");
        number += 1;
    }
    name
}

/// The colours of the active profile's theme. A built-in theme is copied on the first change, so
/// the built-in one stays as it is, and the profile points at the copy.
fn colours_block(
    ui: &Ui,
    edit: &Edit,
    theme_name: &str,
    colors_expanded: &Rc<Cell<bool>>,
    footer_status: &gtk4::Label,
    failed: &Rc<Cell<bool>>,
    rebuild: &Rc<dyn Fn()>,
) -> gtk4::Expander {
    let name = Rc::new(RefCell::new(theme_name.to_string()));
    let Some(theme) = ui.theme_named(theme_name) else {
        return gtk4::Expander::new(Some(text(
            "Colors (theme not found)",
            "Цвета (тема не найдена)",
        )));
    };
    // Every change goes through here: it writes the theme and makes every window use it.
    let change = {
        let ui = ui.clone();
        let edit = Rc::clone(edit);
        let name = Rc::clone(&name);
        let footer_status = footer_status.clone();
        let failed = Rc::clone(failed);
        let rebuild = Rc::clone(rebuild);
        Rc::new(move |edit_theme: &dyn Fn(&mut Theme)| {
            let current = name.borrow().clone();
            let Some(mut theme) = ui.theme_named(&current) else {
                return;
            };
            let copy = is_builtin(&current);
            if copy {
                theme.name = free_name(
                    &ui,
                    &format!("{current} ({})", text("custom", "пользовательская")),
                );
            }
            edit_theme(&mut theme);
            if let Err(reason) = ui.replace_theme_everywhere(theme.clone()) {
                eprintln!(
                    "korterm: {}: {reason}",
                    text("colors not applied", "цвета не применены")
                );
                failed.set(true);
                footer_status.set_label(&format!(
                    "{}: {reason}",
                    text("Colors not applied", "Цвета не применены")
                ));
                return;
            }
            let write_err = crate::settings::config_dir()
                .map(|dir| dir.join("themes"))
                .and_then(|dir| crate::themes::write_user_theme(&dir, &theme).err());
            if copy {
                *name.borrow_mut() = theme.name.clone();
                let chosen = theme.name.clone();
                edit(&move |s: &mut Settings| s.theme = chosen.clone());
                schedule_rebuild(&rebuild);
            }
            if let Some(err) = write_err {
                eprintln!(
                    "korterm: {} {:?}: {err}",
                    text("cannot write theme", "не удалось записать тему"),
                    theme.name
                );
                failed.set(true);
                footer_status.set_label(&format!(
                    "{}: {err}",
                    text(
                        "Colors applied, but theme file was not saved",
                        "Цвета применены, но файл темы не сохранён"
                    )
                ));
            }
        })
    };

    // The colour a slot has now, read from the window, so a button only acts on a real change.
    let colour_of = {
        let ui = ui.clone();
        let name = Rc::clone(&name);
        Rc::new(move |slot: Slot| {
            let current = name.borrow().clone();
            ui.theme_named(&current).map(|theme| shown(&theme, slot))
        })
    };

    let grid = grid();
    grid.set_margin_start(0);
    let mut accent_buttons: Vec<(Slot, gtk4::ColorDialogButton)> = Vec::new();
    for (line, (slot, english, russian)) in SLOTS.iter().enumerate() {
        let slot = *slot;
        let button = colour_button(shown(&theme, slot), {
            let change = Rc::clone(&change);
            let colour_of = Rc::clone(&colour_of);
            move |colour| {
                if colour_of(slot) != Some(colour) {
                    change(&move |theme: &mut Theme| set(theme, slot, colour));
                }
            }
        });
        row(&grid, line as i32, text(english, russian), &button);
        accent_buttons.push((slot, button));
    }
    let ansi = gtk4::Grid::builder()
        .row_spacing(4)
        .column_spacing(4)
        .build();
    for index in 0..16 {
        let button = colour_button(theme.ansi[index], {
            let change = Rc::clone(&change);
            let colour_of = Rc::clone(&colour_of);
            move |colour| {
                if colour_of(Slot::Ansi(index)) != Some(colour) {
                    change(&move |theme: &mut Theme| set(theme, Slot::Ansi(index), colour));
                }
            }
        });
        ansi.attach(&button, (index % 8) as i32, (index / 8) as i32, 1, 1);
    }
    // The 16 ANSI colors span the whole width under their label, which the label column narrows.
    let ansi_label = gtk4::Label::new(Some(text("ANSI colors", "Цвета ANSI")));
    ansi_label.set_xalign(0.0);
    grid.attach(&ansi_label, 0, SLOTS.len() as i32, 2, 1);
    grid.attach(&ansi, 0, SLOTS.len() as i32 + 1, 2, 1);

    let reset = gtk4::Button::with_label(text(
        "Reset accent colors to the theme defaults",
        "Сбросить акцентные цвета к значениям темы",
    ));
    {
        let change = Rc::clone(&change);
        let name = Rc::clone(&name);
        let ui = ui.clone();
        reset.connect_clicked(move |_| {
            change(&|theme: &mut Theme| theme.accents = Default::default());
            let current = name.borrow().clone();
            if let Some(theme) = ui.theme_named(&current) {
                for (slot, button) in &accent_buttons {
                    button.set_rgba(&to_rgba(shown(&theme, *slot)));
                }
            }
        });
    }
    grid.attach(&reset, 0, SLOTS.len() as i32 + 2, 2, 1);

    // Export writes the theme as a file; import reads one, makes it a theme of this window and
    // gives it to this profile. A name that is taken becomes "<name> (imported)".
    let status = gtk4::Label::new(None);
    status.set_xalign(0.0);
    status.set_wrap(true);
    let export = gtk4::Button::with_label(text("Export theme…", "Экспортировать тему…"));
    {
        let ui = ui.clone();
        let name = Rc::clone(&name);
        let status = status.clone();
        export.connect_clicked(move |button| {
            let current = name.borrow().clone();
            let Some(theme) = ui.theme_named(&current) else {
                return;
            };
            let yaml = match crate::themes::to_yaml(&theme) {
                Ok(yaml) => yaml,
                Err(err) => {
                    status.set_label(&format!(
                        "{}: {err}",
                        text("Not exported", "Не экспортировано")
                    ));
                    return;
                }
            };
            let dialog = gtk4::FileDialog::builder()
                .title(text("Export theme", "Экспорт темы"))
                .initial_name(format!("{}.yaml", theme.name))
                .build();
            let window = button
                .root()
                .and_then(|root| root.downcast::<gtk4::Window>().ok());
            let status = status.clone();
            dialog.save(
                window.as_ref(),
                None::<&gtk4::gio::Cancellable>,
                move |result| {
                    // A cancelled dialog is not an error.
                    let Ok(file) = result else {
                        return;
                    };
                    let Some(path) = file.path() else {
                        status.set_label(text(
                            "Not exported: choose a local file",
                            "Не экспортировано: выберите локальный файл",
                        ));
                        return;
                    };
                    match std::fs::write(&path, &yaml) {
                        Ok(()) => status.set_label(&format!(
                            "{} {}",
                            text("Exported to", "Экспортировано в"),
                            path.display()
                        )),
                        Err(err) => status.set_label(&format!(
                            "{}: {err}",
                            text("Not exported", "Не экспортировано")
                        )),
                    }
                },
            );
        });
    }
    let import = gtk4::Button::with_label(text("Import theme…", "Импортировать тему…"));
    {
        let ui = ui.clone();
        let edit = Rc::clone(edit);
        let status = status.clone();
        let footer_status = footer_status.clone();
        let failed = Rc::clone(failed);
        let rebuild = Rc::clone(rebuild);
        import.connect_clicked(move |button| {
            let dialog = gtk4::FileDialog::builder()
                .title(text("Import theme", "Импорт темы"))
                .build();
            let window = button
                .root()
                .and_then(|root| root.downcast::<gtk4::Window>().ok());
            let ui = ui.clone();
            let edit = Rc::clone(&edit);
            let status = status.clone();
            let footer_status = footer_status.clone();
            let failed = Rc::clone(&failed);
            let rebuild = Rc::clone(&rebuild);
            dialog.open(
                window.as_ref(),
                None::<&gtk4::gio::Cancellable>,
                move |result| {
                    let Ok(file) = result else {
                        return;
                    };
                    let Some(path) = file.path() else {
                        status.set_label(text(
                            "Not imported: choose a local file",
                            "Не импортировано: выберите локальный файл",
                        ));
                        return;
                    };
                    let yaml = match crate::themes::read_theme_file(&path) {
                        Ok(yaml) => yaml,
                        Err(err) => {
                            status.set_label(&format!(
                                "{}: {err}",
                                text("Not imported", "Не импортировано")
                            ));
                            return;
                        }
                    };
                    let mut theme = match crate::themes::parse(&yaml) {
                        Ok(theme) => theme,
                        Err(err) => {
                            status.set_label(&format!(
                                "{}: {err}",
                                text("Not imported", "Не импортировано")
                            ));
                            return;
                        }
                    };
                    if ui.theme_named(&theme.name).is_some() {
                        theme.name = free_name(
                            &ui,
                            &format!("{} ({})", theme.name, text("imported", "импортированная")),
                        );
                    }
                    if let Err(reason) = ui.replace_theme_everywhere(theme.clone()) {
                        status.set_label(&format!(
                            "{}: {reason}",
                            text("Not imported", "Не импортировано")
                        ));
                        return;
                    }
                    let write_err = crate::settings::config_dir()
                        .map(|dir| dir.join("themes"))
                        .and_then(|dir| crate::themes::write_user_theme(&dir, &theme).err());
                    let chosen = theme.name.clone();
                    edit(&move |s: &mut Settings| s.theme = chosen.clone());
                    if let Some(err) = write_err {
                        failed.set(true);
                        footer_status.set_label(&format!(
                            "{}: {err}",
                            text("Imported, but not saved", "Импортировано, но не сохранено")
                        ));
                    }
                    schedule_rebuild(&rebuild);
                },
            );
        });
    }
    // Saving under a new name copies the theme as it is shown and gives the copy to this profile.
    // The theme it was copied from stays as it is.
    let save_name = gtk4::Entry::new();
    save_name.set_placeholder_text(Some(text("name for the new theme", "имя новой темы")));
    let save_as = gtk4::Button::with_label(text("Save as new theme", "Сохранить как новую тему"));
    {
        let ui = ui.clone();
        let edit = Rc::clone(edit);
        let status = status.clone();
        let footer_status = footer_status.clone();
        let failed = Rc::clone(failed);
        let name = Rc::clone(&name);
        let rebuild = Rc::clone(rebuild);
        let save_name = save_name.clone();
        save_as.connect_clicked(move |_| {
            let wanted = save_name.text().trim().to_string();
            if wanted.is_empty() {
                status.set_label(text(
                    "Not saved as a theme: enter a name",
                    "Не сохранено как тема: введите имя",
                ));
                return;
            }
            if ui.theme_named(&wanted).is_some() {
                status.set_label(&format!(
                    "{}: {wanted:?} {}",
                    text("Not saved as a theme", "Не сохранено как тема"),
                    text("is already in use", "уже используется")
                ));
                return;
            }
            let current = name.borrow().clone();
            let Some(mut theme) = ui.theme_named(&current) else {
                return;
            };
            theme.name = wanted.clone();
            if let Err(reason) = ui.replace_theme_everywhere(theme.clone()) {
                status.set_label(&format!(
                    "{}: {reason}",
                    text("Not saved as a theme", "Не сохранено как тема")
                ));
                return;
            }
            let write_err = crate::settings::config_dir()
                .map(|dir| dir.join("themes"))
                .and_then(|dir| crate::themes::write_user_theme(&dir, &theme).err());
            edit(&move |s: &mut Settings| s.theme = wanted.clone());
            if let Some(err) = write_err {
                failed.set(true);
                footer_status.set_label(&format!(
                    "{}: {err}",
                    text(
                        "Saved as a theme, but not to a file",
                        "Сохранено как тема, но не записано в файл"
                    )
                ));
            }
            schedule_rebuild(&rebuild);
        });
    }
    let save_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    save_row.append(&save_name);
    save_row.append(&save_as);
    let io = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    io.append(&export);
    io.append(&import);
    grid.attach(&save_row, 0, SLOTS.len() as i32 + 3, 2, 1);
    grid.attach(&io, 0, SLOTS.len() as i32 + 4, 2, 1);
    grid.attach(&status, 0, SLOTS.len() as i32 + 5, 2, 1);

    let expander = gtk4::Expander::new(Some(text("Colors of this theme", "Цвета этой темы")));
    expander.set_expanded(colors_expanded.get());
    {
        let colors_expanded = Rc::clone(colors_expanded);
        expander.connect_expanded_notify(move |expander| {
            colors_expanded.set(expander.is_expanded());
        });
    }
    expander.set_child(Some(&grid));
    expander
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_change_applies_and_persists_before_returning() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.yaml");
        let state = RefCell::new(Settings::default());
        let applied = Cell::new(false);
        apply_preference_change(
            &state,
            Settings::default(),
            &|settings| settings.restore_tabs = true,
            |settings| {
                assert!(settings.restore_tabs);
                assert!(!path.exists());
                applied.set(true);
                Ok(())
            },
            |settings| {
                assert!(applied.get());
                persist_preferences(settings, Some(&path), |_| {
                    assert!(Settings::load(&path).unwrap().restore_tabs);
                    Ok(())
                })
            },
        )
        .unwrap();
        assert!(Settings::load(&path).unwrap().restore_tabs);
    }

    #[test]
    fn preference_change_preserves_newer_settings_from_another_window() {
        let state = RefCell::new(Settings::default());
        let mut current = Settings::default();
        current.font.size += 2.0;
        let newer_size = current.font.size;
        apply_preference_change(
            &state,
            current,
            &|settings| settings.restore_tabs = true,
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(state.borrow().font.size, newer_size);
        assert!(state.borrow().restore_tabs);
    }

    #[test]
    fn rejected_preference_never_updates_state_or_disk() {
        for invalid in [false, true] {
            let state = RefCell::new(Settings::default());
            let original = state.borrow().clone();
            let result = apply_preference_change(
                &state,
                Settings::default(),
                &|settings| {
                    settings.restore_tabs = !settings.restore_tabs;
                    if invalid {
                        settings.font.size = 0.0;
                    }
                },
                |_| Err("synthetic application failure".into()),
                |_| panic!("a rejected change must not be saved"),
            );
            assert!(result.is_err());
            assert_eq!(*state.borrow(), original);
        }
    }

    #[test]
    fn save_failure_keeps_applied_state_and_does_not_sync_autostart() {
        let directory = tempfile::tempdir().unwrap();
        let blocker = directory.path().join("blocked_parent");
        std::fs::write(&blocker, "fixture").unwrap();
        let path = blocker.join("config.yaml");
        let state = RefCell::new(Settings::default());
        let error = apply_preference_change(
            &state,
            Settings::default(),
            &|settings| settings.restore_tabs = true,
            |_| Ok(()),
            |settings| {
                persist_preferences(settings, Some(&path), |_| {
                    panic!("autostart must not change after a failed config write")
                })
            },
        )
        .unwrap_err();
        assert!(state.borrow().restore_tabs);
        assert!(error.contains(text("Applied, but not saved", "Применено, но не сохранено")));
    }

    #[test]
    fn autostart_failure_reports_that_configuration_was_saved() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.yaml");
        let settings = Settings::default();
        let error = persist_preferences(&settings, Some(&path), |_| {
            Err(std::io::Error::other("synthetic autostart failure"))
        })
        .unwrap_err();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        assert!(error.contains(text(
            "Settings saved, but autostart was not synchronized",
            "Настройки сохранены, но автозапуск не синхронизирован"
        )));
        assert!(persist_preferences(&settings, None, |_| {
            panic!("no configuration directory must not change autostart")
        })
        .is_err());
    }

    #[test]
    fn preference_change_saves_only_to_selected_profile_path() {
        let dir = tempfile::tempdir().unwrap();
        let default_path = dir.path().join("config.yaml");
        let default_settings = Settings::default();
        default_settings.save(&default_path).unwrap();

        let (name, work_path) =
            crate::profiles::create_profile(dir.path(), "Work", &Settings::default()).unwrap();
        assert_eq!(name, "Work");

        let state = RefCell::new(Settings::default());
        apply_preference_change(
            &state,
            Settings::default(),
            &|settings| settings.scrollback_lines = Some(25_000),
            |_| Ok(()),
            |settings| persist_preferences(settings, Some(&work_path), |_| Ok(())),
        )
        .unwrap();

        assert_eq!(
            Settings::load(&work_path).unwrap().scrollback_lines,
            Some(25_000)
        );
        assert_eq!(
            Settings::load(&default_path).unwrap().scrollback_lines,
            None
        );
    }

    #[test]
    fn profile_choices_include_external_file_target_when_active() {
        let dir = tempfile::tempdir().unwrap();
        crate::profiles::create_profile(dir.path(), "Work", &Settings::default()).unwrap();
        let external = dir.path().join("custom.yaml");
        let active = crate::profiles::ActiveProfile {
            target: crate::profiles::ProfileTarget::File(external.clone()),
            path: Some(external.clone()),
            explicit_cli: true,
        };
        let (labels, targets, selected) = build_profile_choices(Some(dir.path()), &active);
        assert_eq!(labels.len(), 3);
        assert_eq!(
            targets[selected],
            crate::profiles::ProfileTarget::File(external)
        );
    }

    #[test]
    fn session_command_round_trip() {
        let argv = vec!["/bin/bash".to_string(), "--login".to_string()];
        let formatted = format_profile_command(&argv);
        assert_eq!(parse_profile_command(&formatted).unwrap(), argv);
        assert!(parse_profile_command("   ").unwrap().is_empty());
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_preferences_autosave_language_switch_and_pending_text_before_close() {
        gtk4::init().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.yaml");
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = {
            let state = state.clone();
            let path = path.clone();
            Rc::new(move |change| {
                let current = state.borrow().clone();
                apply_preference_change(
                    &state,
                    current,
                    change,
                    |_| Ok(()),
                    |settings| persist_preferences(settings, Some(&path), |_| Ok(())),
                )
                .unwrap();
            })
        };
        let page = system_page(&state, &edit);
        let language = page
            .child_at(1, 0)
            .unwrap()
            .downcast::<gtk4::DropDown>()
            .unwrap();
        language.set_selected(1);
        assert_eq!(
            Settings::load(&path).unwrap().language,
            LanguagePreference::English
        );
        let restore = page
            .child_at(1, 2)
            .unwrap()
            .downcast::<gtk4::Switch>()
            .unwrap();
        restore.set_active(true);
        assert!(Settings::load(&path).unwrap().restore_tabs);
        let input = entry("Before close", {
            let edit = edit.clone();
            move |value| edit(&|settings| settings.font.family = value.clone())
        });
        let close = close_button();
        assert_eq!(close.label().as_deref(), Some(text("Close", "Закрыть")));
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        column.append(&page);
        column.append(&input);
        column.append(&close);
        let window = gtk4::Window::new();
        window.set_title(Some("Korterm preferences autosave fixture"));
        window.set_child(Some(&column));
        protect_unsaved_close(&window, Rc::new(Cell::new(false)));
        window.present();
        let pump = |millis| {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        pump(200);
        input.grab_focus();
        pump(50);
        input.set_text("Monospace");
        println!("PREFERENCES_AUTOSAVE_FIXTURE_READY");
        pump(1500);
        close.emit_clicked();
        pump(100);
        assert!(!window.is_visible());
        let restarted = Settings::load(&path).unwrap();
        assert_eq!(restarted.font.family, "Monospace");
        assert_eq!(restarted.language, LanguagePreference::English);
        assert!(restarted.restore_tabs);
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_preferences_rebuilder_stays_alive_and_preserves_page_across_rebuild() {
        gtk4::init().unwrap();
        let notebook = gtk4::Notebook::new();
        let rebuilds = Rc::new(Cell::new(0usize));
        let captured = Rc::new(());
        let captured_weak = Rc::downgrade(&captured);
        let (rebuilder, rebuild) = create_rebuilder({
            let notebook = notebook.downgrade();
            let rebuilds = Rc::clone(&rebuilds);
            move |_| {
                let _keep_captured = &captured;
                let Some(notebook) = notebook.upgrade() else {
                    return;
                };
                rebuilds.set(rebuilds.get() + 1);
                let current_page = notebook.current_page();
                while notebook.n_pages() > 0 {
                    notebook.remove_page(Some(0));
                }
                notebook.append_page(
                    &gtk4::Box::new(gtk4::Orientation::Vertical, 0),
                    Some(&gtk4::Label::new(Some("System"))),
                );
                notebook.append_page(
                    &gtk4::Box::new(gtk4::Orientation::Vertical, 0),
                    Some(&gtk4::Label::new(Some("Profiles"))),
                );
                if let Some(page) = current_page {
                    notebook.set_current_page(Some(page));
                }
            }
        });
        rebuild();
        notebook.set_current_page(Some(1));

        let window = gtk4::Window::builder().child(&notebook).build();
        let slot_for_check = Rc::downgrade(&rebuilder);
        window.connect_destroy(move |_| {
            *rebuilder.borrow_mut() = None;
        });
        window.present();

        schedule_rebuild(&rebuild);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while rebuilds.get() < 2 && std::time::Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(rebuilds.get(), 2);
        assert_eq!(notebook.current_page(), Some(1));
        assert!(captured_weak.upgrade().is_some());
        assert!(slot_for_check.upgrade().is_some());

        window.destroy();
        drop(window);
        while glib::MainContext::default().iteration(false) {}
        assert!(captured_weak.upgrade().is_none());
        assert!(slot_for_check.upgrade().is_none());
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_settings_path_is_read_only_without_selection_or_keyboard_focus() {
        gtk4::init().unwrap();
        let label = settings_path_label("/example/config.yaml");
        assert_eq!(label.text(), "/example/config.yaml");
        assert!(!label.is_selectable());
        assert!(!label.is_focusable());
        assert!(label.wraps());
        let window = gtk4::Window::builder().child(&label).build();
        window.present();
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(label.selection_bounds(), None);
        assert!(!label.grab_focus());
        window.destroy();
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_preferences_pages_scroll_independently_and_body_has_no_outer_margin() {
        gtk4::init().unwrap();
        let state = Rc::new(RefCell::new(Settings::default()));
        let edit: Edit = Rc::new(|_| {});

        let notebook = gtk4::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_hexpand(true);
        notebook.set_vexpand(true);
        let system_scroll = scrolled_page(&system_page(&state, &edit));
        let shortcuts_scroll = scrolled_page(&shortcuts_page(&state, &edit));
        notebook.append_page(&system_scroll, Some(&gtk4::Label::new(Some("System"))));
        notebook.append_page(
            &shortcuts_scroll,
            Some(&gtk4::Label::new(Some("Shortcuts"))),
        );

        let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        footer.append(&close_button());
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        column.set_margin_top(12);
        column.set_margin_bottom(12);
        column.set_margin_start(12);
        column.set_margin_end(12);
        column.set_hexpand(true);
        column.set_vexpand(true);
        column.append(&notebook);
        column.append(&footer);

        let body = crate::modal::wrap_body(&column);
        let window = gtk4::Window::builder()
            .default_width(620)
            .default_height(620)
            .child(&body)
            .build();
        crate::modal::style_window(&window, true);
        window.present();

        let pump = |millis| {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        pump(250);

        let child = window.child().unwrap();
        assert_eq!(child.margin_top(), 0);
        assert_eq!(child.margin_bottom(), 0);
        assert_eq!(child.margin_start(), 0);
        assert_eq!(child.margin_end(), 0);

        let sys_adj = system_scroll.vadjustment();
        assert!(
            sys_adj.upper() <= sys_adj.page_size() + 1.0,
            "System page should not scroll into empty space: upper={}, page_size={}",
            sys_adj.upper(),
            sys_adj.page_size()
        );

        notebook.set_current_page(Some(1));
        let short_adj = shortcuts_scroll.vadjustment();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while short_adj.upper() <= sys_adj.upper() + 100.0 && std::time::Instant::now() < until {
            pump(10);
        }
        assert!(
            short_adj.upper() > sys_adj.upper() + 100.0,
            "Shortcuts page ({}) should be much taller than System page ({})",
            short_adj.upper(),
            sys_adj.upper()
        );

        window.destroy();
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_preferences_layout_fits_zoomed_tabs_and_scales_without_horizontal_scroll() {
        gtk4::init().expect("GTK display");
        let parent = gtk4::Window::new();
        parent.set_default_size(1280, 900);
        parent.present();
        let mut settings = Settings::default();
        settings.interface_scale = 150;
        let state = Rc::new(RefCell::new(settings));
        let edit: Edit = Rc::new(|_| {});

        let notebook = gtk4::Notebook::new();
        notebook.append_page(
            &scrolled_page(&system_page(&state, &edit)),
            Some(&gtk4::Label::new(Some(text("System", "Система")))),
        );
        notebook.append_page(
            &scrolled_page(&behaviour_page(&state.borrow(), &edit)),
            Some(&gtk4::Label::new(Some(text("Behavior", "Поведение")))),
        );
        notebook.append_page(
            &scrolled_page(&crate::plugins::page(&state, &edit)),
            Some(&gtk4::Label::new(Some(text("Plugins", "Плагины")))),
        );
        notebook.append_page(
            &scrolled_page(&shortcuts_page(&state, &edit)),
            Some(&gtk4::Label::new(Some(text(
                "Shortcuts",
                "Сочетания клавиш",
            )))),
        );
        let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        footer.append(&close_button());
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        column.set_margin_top(12);
        column.set_margin_bottom(12);
        column.set_margin_start(12);
        column.set_margin_end(12);
        column.set_hexpand(true);
        column.set_vexpand(true);
        notebook.set_hexpand(true);
        notebook.set_vexpand(true);
        column.append(&notebook);
        column.append(&footer);

        let (default_w, default_h) =
            preferences_dialog_size(Some(&parent), &column, &notebook, 150);
        notebook.set_scrollable(false);
        let (column_min_w, _, _, _) = column.measure(gtk4::Orientation::Horizontal, -1);
        notebook.set_scrollable(true);
        let (mon_w, _) = crate::plugins::monitor_work_bounds(Some(&parent));

        let body = crate::modal::wrap_body(&column);
        let window = gtk4::Window::builder()
            .transient_for(&parent)
            .default_width(default_w)
            .default_height(default_h)
            .resizable(true)
            .child(&body)
            .build();
        crate::modal::style_window(&window, true);
        window.present();

        let pump = |millis| {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        pump(200);
        let expected_min = ((620 * 150 + 50) / 100).min((mon_w - 64).max(320));
        assert!(
            window.width() >= expected_min - 2,
            "zoomed preferences should expand to >= {expected_min}, got {}",
            window.width()
        );
        assert!(
            window.width() >= column_min_w,
            "preferences width {} should fit column_min_w {column_min_w}",
            window.width()
        );
        window.destroy();
        parent.close();
    }
}
