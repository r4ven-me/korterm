//! The session recordings browser: a window listing what the recording plugin has recorded
//! (`korterm_record::list_sessions`, KorTerm's independent recording index), with a way to view
//! a session's own output and to delete it. Opened from the record button's menu
//! ("Session recordings…", `win.show-recordings`).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use gtk4::glib;
use gtk4::glib::object::ObjectExt;
use gtk4::glib::WeakRef;
use gtk4::prelude::*;
use gtk4::{gdk, pango};
use korterm_core::{ReplayStatus, TermSize};
use korterm_record::Session;

use crate::i18n::{is_russian, text};
use crate::Ui;

thread_local! {
    /// At most one browser window; opening it again brings the existing one forward instead of
    /// stacking another.
    static OPEN: WeakRef<gtk4::Window> = WeakRef::new();
    static TARGET: RefCell<std::rc::Weak<Ui>> = const { RefCell::new(std::rc::Weak::new()) };
    static JOB: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

const STYLE: &str = r#"
.recordings-header {
    border-bottom: 1px solid alpha(@theme_fg_color, 0.16);
}
window.korterm-modal-window .recordings-header label,
.recordings-header label {
    color: #fbfdf3;
    font-weight: 600;
    font-size: 0.85em;
}
.recordings row {
    padding: 0;
    border-bottom: 1px solid alpha(@theme_fg_color, 0.1);
}
.recordings row:last-child {
    border-bottom: none;
}
window.korterm-modal-window .recordings label.recording-live,
.recordings label.recording-live {
    color: #fbfcd9;
}
window.korterm-modal-window .recordings label.recording-failed,
.recordings label.recording-failed {
    color: #fbfdf0;
}
.recordings-window button:not(.titlebutton):not(.close):not(.minimize):not(.maximize) {
    min-width: 26px;
    min-height: 28px;
    padding: 4px 10px;
    margin: 0;
}
"#;

const PLAYBACK_BAR_STYLE: &str = r#"
.playback-bar {
    background-color: #3b4252;
    color: #fdfdfd;
    border: 1px solid #4c566a;
    border-radius: 10px;
    padding: 4px 10px;
    margin: 2px 6px 4px 6px;
}
paned.hosts-shown .playback-bar {
    margin-left: 2px;
}
paned.ai-shown .playback-bar {
    margin-right: 2px;
}
.playback-bar .playback-badge {
    background-color: #343b49;
    border: 1px solid #4c566a;
    border-radius: 7px;
    padding: 2px 8px;
}
.playback-bar .playback-badge-icon {
    color: #fbfdf6;
}
.playback-bar .playback-badge-label {
    color: #fdfdfd;
    font-weight: 600;
    font-size: 0.9em;
}
.playback-bar .playback-status {
    color: #fbfdf3;
    font-size: 0.9em;
}
.playback-bar button,
.playback-bar button:backdrop {
    background-image: none;
    border-image: none;
    box-shadow: none;
    background-color: #434c5e;
    color: #fdfdfd;
    border: 1px solid #4c566a;
    border-radius: 7px;
    min-height: 28px;
    min-width: 26px;
    padding: 2px 10px;
}
.playback-bar button label,
.playback-bar button image {
    color: inherit;
}
.playback-bar button:hover {
    background-color: #4c566a;
    border-color: #88c0d0;
    color: #fdfdfd;
}
.playback-bar button:active {
    background-color: #2e3440;
    border-color: #88c0d0;
    color: #fdfdfd;
}
.playback-bar button:disabled {
    opacity: 0.45;
}
.playback-bar button.playback-replay-primary,
.playback-bar button.playback-replay-primary:backdrop {
    background-color: #88c0d0;
    border-color: #88c0d0;
    color: #fbfdf7;
}
.playback-bar button.playback-replay-primary:hover {
    background-color: #8fbcbb;
    border-color: #8fbcbb;
    color: #fbfdf1;
}
.playback-bar button.playback-replay-primary:active {
    background-color: #81a1c1;
    border-color: #81a1c1;
    color: #fbfce9;
}
"#;

#[derive(Clone)]
struct ColumnGroups {
    host: gtk4::SizeGroup,
    start: gtk4::SizeGroup,
    duration: gtk4::SizeGroup,
    size: gtk4::SizeGroup,
    flags: gtk4::SizeGroup,
    status: gtk4::SizeGroup,
    actions: gtk4::SizeGroup,
}

impl ColumnGroups {
    fn new() -> Self {
        let group = || gtk4::SizeGroup::new(gtk4::SizeGroupMode::Horizontal);
        Self {
            host: group(),
            start: group(),
            duration: group(),
            size: group(),
            flags: group(),
            status: group(),
            actions: group(),
        }
    }
}

fn header_label(caption: &str, xalign: f32) -> gtk4::Label {
    let label = gtk4::Label::new(Some(caption));
    label.set_xalign(xalign);
    label
}

fn build_header_row(groups: &ColumnGroups) -> gtk4::Box {
    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    header.add_css_class("recordings-header");
    header.set_margin_top(6);
    header.set_margin_bottom(6);
    header.set_margin_start(8);
    header.set_margin_end(8);
    let host = header_label(text("Session", "Сеанс"), 0.0);
    let start = header_label(text("Started", "Начало"), 0.0);
    let duration = header_label(text("Duration", "Длит."), 1.0);
    let size = header_label(text("Size", "Размер"), 1.0);
    let flags = header_label(text("Flags", "Флаги"), 0.5);
    let status = header_label(text("Status", "Статус"), 0.0);
    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    groups.host.add_widget(&host);
    groups.start.add_widget(&start);
    groups.duration.add_widget(&duration);
    groups.size.add_widget(&size);
    groups.flags.add_widget(&flags);
    groups.status.add_widget(&status);
    groups.actions.add_widget(&actions);
    for widget in [&host, &start, &duration, &size, &flags, &status] {
        header.append(widget);
    }
    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    header.append(&spacer);
    header.append(&actions);
    header
}

pub(crate) fn format_playback_duration(duration: Duration) -> String {
    let total = duration.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub(crate) fn playback_status_label(status: ReplayStatus) -> String {
    let state = if status.finished {
        text("Finished", "Завершено")
    } else if status.paused {
        text("Paused", "Пауза")
    } else {
        text("Playing", "Воспроизведение")
    };
    format!(
        "{state} · {} / {}",
        format_playback_duration(status.position),
        format_playback_duration(status.duration)
    )
}

type PlaybackBarKey = (bool, bool, u64, u64);

#[derive(Clone)]
pub(crate) struct PlaybackBar {
    pub widget: gtk4::Box,
    status: gtk4::Label,
    pause: gtk4::Button,
    replay: gtk4::Button,
    last_state: Rc<std::cell::Cell<Option<PlaybackBarKey>>>,
}

impl PlaybackBar {
    pub(crate) fn new(
        on_toggle_pause: impl Fn() + 'static,
        on_replay: impl Fn() + 'static,
    ) -> Self {
        crate::chrome_theme::register_terminal(PLAYBACK_BAR_STYLE);
        let widget = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        widget.add_css_class("playback-bar");
        widget.set_visible(false);

        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        row.set_hexpand(true);

        let badge = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        badge.add_css_class("playback-badge");
        badge.set_valign(gtk4::Align::Center);
        let badge_icon = crate::tabler_icons::role_image("eye", crate::tabler_icons::Role::Compact)
            .expect("bundled eye icon");
        badge_icon.add_css_class("playback-badge-icon");
        let badge_label = gtk4::Label::new(Some(text(
            "Read-only playback",
            "Воспроизведение · только чтение",
        )));
        badge_label.add_css_class("playback-badge-label");
        badge_label.set_ellipsize(pango::EllipsizeMode::End);
        badge.append(&badge_icon);
        badge.append(&badge_label);
        row.append(&badge);

        let status = gtk4::Label::new(None);
        status.add_css_class("playback-status");
        status.set_xalign(0.0);
        status.set_ellipsize(pango::EllipsizeMode::End);
        row.append(&status);

        let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);

        let pause = gtk4::Button::with_label(text("Pause", "Пауза"));
        pause.set_focusable(false);
        pause.set_focus_on_click(false);
        pause.set_size_request(26, 28);
        crate::chrome::set_tooltip(
            &pause,
            text(
                "Pause or resume playback (Space)",
                "Пауза или продолжение воспроизведения (Пробел)",
            ),
        );
        pause.connect_clicked(move |_| on_toggle_pause());
        row.append(&pause);

        let replay = gtk4::Button::new();
        replay.set_focusable(false);
        replay.set_focus_on_click(false);
        replay.set_size_request(26, 28);
        let replay_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        replay_row.append(
            &crate::tabler_icons::role_image("refresh", crate::tabler_icons::Role::Compact)
                .expect("bundled refresh icon"),
        );
        replay_row.append(&gtk4::Label::new(Some(text("Replay", "Проиграть ещё раз"))));
        replay.set_child(Some(&replay_row));
        crate::chrome::set_tooltip(
            &replay,
            text(
                "Replay recording from the start (R)",
                "Проиграть запись с самого начала (R)",
            ),
        );
        replay.connect_clicked(move |_| on_replay());
        row.append(&replay);

        let scroll = gtk4::ScrolledWindow::builder()
            .child(&row)
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(false)
            .hexpand(true)
            .build();
        widget.append(&scroll);

        Self {
            widget,
            status,
            pause,
            replay,
            last_state: Rc::new(std::cell::Cell::new(None)),
        }
    }

    pub(crate) fn sync(&self, status: Option<ReplayStatus>) {
        let Some(st) = status else {
            if self.widget.is_visible() {
                self.widget.set_visible(false);
            }
            self.last_state.set(None);
            return;
        };
        if !self.widget.is_visible() {
            self.widget.set_visible(true);
        }
        let key = (
            st.paused,
            st.finished,
            st.position.as_secs(),
            st.duration.as_secs(),
        );
        if self.last_state.replace(Some(key)) == Some(key) {
            return;
        }
        self.status.set_text(&playback_status_label(st));
        self.pause.set_label(if st.paused {
            text("Resume", "Продолжить")
        } else {
            text("Pause", "Пауза")
        });
        self.pause.set_sensitive(!st.finished);
        if st.finished {
            self.replay.add_css_class("playback-replay-primary");
        } else {
            self.replay.remove_css_class("playback-replay-primary");
        }
    }
}

fn install_style() {
    crate::chrome_theme::register(STYLE);
}

/// Opens the browser, or brings the one already open to the front.
pub fn open(ui: &Rc<Ui>) {
    TARGET.with(|target| *target.borrow_mut() = Rc::downgrade(ui));
    if let Some(window) = OPEN.with(WeakRef::upgrade) {
        window.set_transient_for(Some(&ui.window));
        window.present();
        return;
    }
    install_style();
    let window: gtk4::Window = gtk4::ApplicationWindow::builder()
        .application(&ui.app)
        .transient_for(&ui.window)
        .title(text("Session recordings", "Записи сеансов"))
        .default_width(780)
        .default_height(420)
        .build()
        .upcast();

    let groups = ColumnGroups::new();
    let header_row = build_header_row(&groups);
    let list = gtk4::ListBox::new();
    list.add_css_class("recordings");
    list.set_selection_mode(gtk4::SelectionMode::None);
    let table = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    table.append(&header_row);
    table.append(&list);
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&table)
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .build();

    let native_frame = crate::chrome_theme::native_frame();
    let refresh = crate::tabler_icons::named_button("korterm-tabler-refresh-symbolic");
    refresh.set_size_request(28, 28);
    let refresh_tip = text("Refresh", "Обновить");
    crate::chrome::set_tooltip(&refresh, refresh_tip);
    refresh.update_property(&[gtk4::accessible::Property::Label(refresh_tip)]);
    if !native_frame {
        let header = gtk4::HeaderBar::new();
        header.set_show_title_buttons(true);
        header.pack_start(&refresh);
        window.set_titlebar(Some(&header));
    }
    crate::modal::style_window(&window, true);

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.add_css_class("recordings-window");
    if native_frame {
        let toolbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        toolbar.set_margin_top(8);
        toolbar.set_margin_start(12);
        toolbar.set_margin_end(12);
        refresh.set_halign(gtk4::Align::Start);
        toolbar.append(&refresh);
        column.append(&toolbar);
    }
    let explanation = gtk4::Label::new(Some(text(
        "Timed read-only playback. Space: pause/resume; R: restart (with terminal focused). One recording password in the system keyring is shared by encrypted recording and playback; replacing it may require manual entry for older archives.",
        "Воспроизведение по времени только для чтения. Пробел: пауза/продолжение; R: перезапуск (когда терминал в фокусе). Один пароль в системном хранилище ключей используется и для шифрования новых записей, и для воспроизведения; после его замены для старых архивов может потребоваться ручной ввод.",
    )));
    explanation.set_xalign(0.0);
    explanation.set_wrap(true);
    explanation.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    explanation.set_margin_top(12);
    explanation.set_margin_bottom(6);
    explanation.set_margin_start(12);
    explanation.set_margin_end(12);
    column.append(&explanation);
    let forget = gtk4::Button::with_label(text(
        "Forget saved recording password",
        "Забыть сохранённый пароль записей",
    ));
    forget.set_halign(gtk4::Align::Start);
    forget.set_size_request(26, 28);
    forget.set_margin_start(12);
    forget.set_margin_end(12);
    forget.set_margin_bottom(6);
    let status = gtk4::Label::new(None);
    status.set_xalign(0.0);
    status.set_wrap(true);
    status.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    status.set_margin_start(12);
    status.set_margin_end(12);
    status.set_margin_bottom(6);
    status.set_visible(false);
    column.append(&forget);
    column.append(&status);
    let weak_status = status.downgrade();
    forget.connect_clicked(move |button| {
        cancel_job();
        button.set_sensitive(false);
        let button = button.downgrade();
        let status = weak_status.clone();
        glib::spawn_future_local(async move {
            let result = crate::keyring::remove_recording_password().await;
            if result.is_ok() {
                crate::record::set_cached_keyring_password(None);
                crate::notify_recording_config_changed();
            }
            if let Some(status) = status.upgrade() {
                match &result {
                    Ok(()) => status.remove_css_class("error"),
                    Err(_) => status.add_css_class("error"),
                }
                status.set_label(&match result {
                    Ok(()) => text(
                        "Saved recording password forgotten.",
                        "Сохранённый пароль записей удалён.",
                    )
                    .into(),
                    Err(err) => {
                        if is_russian() {
                            format!("Не удалось удалить пароль: {err}")
                        } else {
                            format!("Could not forget the password: {err}")
                        }
                    }
                });
                status.set_visible(true);
            }
            if let Some(button) = button.upgrade() {
                button.set_sensitive(true);
            }
        });
    });
    column.append(&scroll);
    window.set_child(Some(&column));

    rebuild(&list, &window, &groups, ui);
    {
        let list = list.downgrade();
        let window = window.downgrade();
        let groups = groups.clone();
        refresh.connect_clicked(move |_| {
            if let (Some(list), Some(window), Some(ui)) =
                (list.upgrade(), window.upgrade(), current_target())
            {
                rebuild(&list, &window, &groups, &ui);
            }
        });
    }

    escape_closes(&window);
    window.connect_close_request(|window| {
        cleanup_browser(window);
        glib::Propagation::Proceed
    });
    window.connect_destroy(cleanup_browser);
    OPEN.with(|weak| weak.set(Some(&window)));
    window.present();
}

/// Reads the index again and shows what it holds, newest first. `parent` is where an error, the
/// delete confirmation, and the password prompt are shown.
fn rebuild(list: &gtk4::ListBox, parent: &gtk4::Window, groups: &ColumnGroups, ui: &Rc<Ui>) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let sessions = match korterm_record::list_sessions() {
        Ok(sessions) => sessions,
        Err(err) => {
            let message = if is_russian() {
                format!("Не удалось прочитать записи: {err}")
            } else {
                format!("Could not read the recordings: {err}")
            };
            let label = gtk4::Label::new(Some(&message));
            label.set_margin_top(12);
            label.set_margin_bottom(12);
            label.set_wrap(true);
            list.append(&label);
            return;
        }
    };
    if sessions.is_empty() {
        let label = gtk4::Label::new(Some(text("No recordings yet.", "Записей пока нет.")));
        label.add_css_class("dim-label");
        label.set_margin_top(12);
        label.set_margin_bottom(12);
        list.append(&label);
        return;
    }
    for session in sessions {
        list.append(&row(session, list, parent, groups, ui));
    }
}

fn status_text(session: &Session) -> (String, Option<&'static str>) {
    match (session.end_time.is_some(), session.exit_code) {
        (false, _) => (
            text("recording…", "идёт запись…").to_string(),
            Some("recording-live"),
        ),
        (true, Some(0)) => (text("exit 0", "код 0").to_string(), None),
        (true, Some(code)) => (
            if is_russian() {
                format!("код {code}")
            } else {
                format!("exit {code}")
            },
            Some("recording-failed"),
        ),
        (true, None) => (text("stopped", "остановлена").to_string(), None),
    }
}

fn status_tooltip(session: &Session) -> String {
    match (session.end_time.is_some(), session.exit_code) {
        (false, _) => text("Recording is still in progress", "Запись ещё идёт").to_string(),
        (true, Some(code)) => {
            if is_russian() {
                format!("Сеанс завершился с кодом {code}")
            } else {
                format!("Session exited with code {code}")
            }
        }
        (true, None) => text(
            "Recording stopped before the session exited (no exit code)",
            "Запись остановлена до завершения сеанса (код завершения отсутствует)",
        )
        .to_string(),
    }
}

fn flags_display(session: &Session) -> (String, &'static str) {
    let text_value = match (session.encrypted, session.compressed, is_russian()) {
        (true, true, _) => "🔒".to_string(),
        (true, false, true) => "🔒 без сжатия".to_string(),
        (true, false, false) => "🔒 raw".to_string(),
        (false, false, true) => "без сжатия".to_string(),
        (false, false, false) => "raw".to_string(),
        (false, true, _) => "—".to_string(),
    };
    let tip = match (session.encrypted, session.compressed) {
        (true, true) => text("Encrypted and compressed", "Зашифрована и сжата"),
        (true, false) => text("Encrypted, uncompressed", "Зашифрована, без сжатия"),
        (false, false) => text("Unencrypted, uncompressed", "Без шифрования и без сжатия"),
        (false, true) => text("Unencrypted, compressed", "Без шифрования, сжата"),
    };
    (text_value, tip)
}

/// A human size, the same steps `korec ls` uses: bytes up to 1000, then K/M/G.
fn human_size(bytes: Option<i64>) -> String {
    let Some(bytes) = bytes else {
        return "-".to_string();
    };
    let mut size = bytes as f64;
    let units = if is_russian() {
        ["Б", "К", "М", "Г"]
    } else {
        ["B", "K", "M", "G"]
    };
    for (index, unit) in units.into_iter().enumerate() {
        if size < 1000.0 || index == 3 {
            return if index == 0 {
                format!("{size:.0}{unit}")
            } else {
                format!("{size:.1}{unit}")
            };
        }
        size /= 1000.0;
    }
    if is_russian() {
        format!("{size:.1}Г")
    } else {
        format!("{size:.1}G")
    }
}

fn row(
    session: Session,
    list: &gtk4::ListBox,
    parent: &gtk4::Window,
    groups: &ColumnGroups,
    _ui: &Rc<Ui>,
) -> gtk4::ListBoxRow {
    let (status, status_class) = status_text(&session);

    let host = gtk4::Label::new(Some(session.remote_host.as_deref().unwrap_or("-")));
    host.set_xalign(0.0);
    host.set_width_chars(16);
    host.set_ellipsize(pango::EllipsizeMode::End);
    if let Some(remote) = session.remote_host.as_deref() {
        crate::chrome::set_tooltip(&host, remote);
    }

    let start = gtk4::Label::new(Some(&session.start_time));
    start.set_xalign(0.0);
    start.set_width_chars(25);

    let duration = gtk4::Label::new(Some(&session.duration_sec.map_or_else(
        || "-".to_string(),
        |duration| {
            if is_russian() {
                format!("{duration} с")
            } else {
                format!("{duration}s")
            }
        },
    )));
    duration.set_xalign(1.0);
    duration.set_width_chars(6);

    let size = gtk4::Label::new(Some(&human_size(session.cast_size)));
    size.set_xalign(1.0);
    size.set_width_chars(7);

    let (flags_text, flags_tip) = flags_display(&session);
    let flags = gtk4::Label::new(Some(&flags_text));
    flags.set_xalign(0.5);
    flags.set_width_chars(if is_russian() { 12 } else { 6 });
    crate::chrome::set_tooltip(&flags, flags_tip);

    let status_label = gtk4::Label::new(Some(&status));
    status_label.set_xalign(0.0);
    status_label.set_width_chars(if is_russian() { 14 } else { 11 });
    crate::chrome::set_tooltip(&status_label, &status_tooltip(&session));
    if let Some(class) = status_class {
        status_label.add_css_class(class);
    }

    let view = crate::tabler_icons::named_button("korterm-tabler-player-play-symbolic");
    view.set_size_request(28, 28);
    let view_tip = text(
        "Read-only playback — Space: pause/resume, R: restart",
        "Воспроизведение только для чтения — Пробел: пауза/продолжение, R: перезапуск",
    );
    crate::chrome::set_tooltip(&view, view_tip);
    view.update_property(&[gtk4::accessible::Property::Label(view_tip)]);
    let delete = crate::tabler_icons::named_button("korterm-tabler-trash-symbolic");
    delete.set_size_request(28, 28);
    let delete_tip = text("Delete…", "Удалить…");
    crate::chrome::set_tooltip(&delete, delete_tip);
    delete.update_property(&[gtk4::accessible::Property::Label(delete_tip)]);

    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    actions.append(&view);
    actions.append(&delete);

    groups.host.add_widget(&host);
    groups.start.add_widget(&start);
    groups.duration.add_widget(&duration);
    groups.size.add_widget(&size);
    groups.flags.add_widget(&flags);
    groups.status.add_widget(&status_label);
    groups.actions.add_widget(&actions);

    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(8);
    content.set_margin_end(8);
    for widget in [&host, &start, &duration, &size, &flags, &status_label] {
        content.append(widget);
    }
    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    content.append(&spacer);
    content.append(&actions);

    {
        let session = session.clone();
        let parent = parent.downgrade();
        view.connect_clicked(move |_| {
            if let Some(parent) = parent.upgrade() {
                if let Some(ui) = current_target() {
                    view_session(session.clone(), parent, ui);
                } else {
                    report(
                        &parent,
                        text("No destination terminal", "Нет целевого терминала"),
                        text(
                            "Open this browser from an available terminal window first.",
                            "Сначала откройте это окно из доступного окна терминала.",
                        ),
                    );
                }
            }
        });
    }
    {
        let session = session.clone();
        let list = list.downgrade();
        let parent = parent.downgrade();
        let groups = groups.clone();
        delete.connect_clicked(move |_| {
            if let (Some(list), Some(parent), Some(ui)) =
                (list.upgrade(), parent.upgrade(), current_target())
            {
                confirm_delete(session.clone(), &list, &parent, &groups, &ui);
            }
        });
    }

    let widget = gtk4::ListBoxRow::new();
    widget.set_child(Some(&content));
    widget.set_activatable(false);
    widget.set_selectable(false);
    widget
}

fn confirm_delete(
    session: Session,
    list: &gtk4::ListBox,
    parent: &gtk4::Window,
    groups: &ColumnGroups,
    _ui: &Rc<Ui>,
) {
    let host = session.remote_host.as_deref();
    let message = if is_russian() {
        host.map_or_else(
            || "Удалить запись этого сеанса?".to_string(),
            |host| format!("Удалить запись сеанса «{host}»?"),
        )
    } else {
        let subject = host.unwrap_or("this session");
        format!("Delete the recording of “{subject}”?")
    };
    let list = list.clone();
    let parent_owned = parent.clone();
    let groups = groups.clone();
    crate::modal::confirm(
        Some(parent),
        &message,
        text(
            "This removes its file for good.",
            "Файл записи будет удалён безвозвратно.",
        ),
        text("Cancel", "Отмена"),
        text("Delete", "Удалить"),
        crate::modal::ConfirmStyle::Destructive,
        move |accepted| {
            if !accepted {
                return;
            }
            if let Err(err) = korterm_record::delete_session(&session, false) {
                report(
                    &parent_owned,
                    text("The recording was not deleted", "Запись не была удалена"),
                    &err,
                );
            }
            if let Some(ui) = current_target() {
                rebuild(&list, &parent_owned, &groups, &ui);
            }
        },
    );
}

fn cleanup_browser(window: &gtk4::Window) {
    // A late destroy from a previously closed browser must not clear its replacement.
    if OPEN.with(WeakRef::upgrade).as_ref() != Some(window) {
        return;
    }
    cancel_job();
    OPEN.with(|weak| weak.set(None::<&gtk4::Window>));
    TARGET.with(|target| *target.borrow_mut() = std::rc::Weak::new());
}

fn current_target() -> Option<Rc<Ui>> {
    TARGET
        .with(|target| target.borrow().upgrade())
        .filter(|ui| ui.window.application().is_some())
}

fn cancel_job() {
    JOB.with(|job| {
        if let Some(cancel) = job.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
    });
}

fn escape_closes(window: &gtk4::Window) {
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
}

/// A bounded single worker: repeated clicks never queue scrypt jobs or decrypted casts.
static WORKING: AtomicBool = AtomicBool::new(false);
const MAX_CAST: usize = 64 << 20;
const MAX_EVENTS: usize = 500_000;

#[derive(Debug, PartialEq)]
pub(crate) struct CastEvent {
    pub(crate) time: f64,
    pub(crate) kind: String,
    pub(crate) data: String,
}

impl Drop for CastEvent {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.data.zeroize();
    }
}

/// Initial geometry and ordered timed output/resize events for read-only playback.
#[derive(Debug)]
pub(crate) struct ParsedCast {
    pub(crate) size: TermSize,
    pub(crate) events: Vec<CastEvent>,
}

fn dimensions(width: u64, height: u64) -> Result<TermSize, String> {
    if width < 2 || height == 0 || width > 1000 || height > 1000 || width * height > 250_000 {
        return Err(text(
            "Invalid or excessive recording dimensions",
            "Некорректный или недопустимо большой размер записи",
        )
        .into());
    }
    Ok(TermSize::new(width as usize, height as usize))
}

fn parse_cast(raw: &[u8], cancel: &AtomicBool) -> Result<ParsedCast, String> {
    if raw.len() > MAX_CAST {
        return Err(text(
            "Recording exceeds the 64 MiB preview limit",
            "Запись превышает ограничение предпросмотра в 64 МиБ",
        )
        .into());
    }
    let cast_text = std::str::from_utf8(raw).map_err(|_| {
        text(
            "Recording is not UTF-8",
            "Запись не содержит корректный текст UTF-8",
        )
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Err(text("Cancelled", "Отменено").into());
    }
    let mut lines = cast_text.lines();
    let header: serde_json::Value = serde_json::from_str(lines.next().ok_or(text(
        "Missing asciicast header",
        "Отсутствует заголовок asciicast",
    ))?)
    .map_err(|err| {
        if is_russian() {
            format!("Некорректный заголовок asciicast: {err}")
        } else {
            format!("Invalid asciicast header: {err}")
        }
    })?;
    if header["version"].as_u64() != Some(2) {
        return Err(text(
            "Only asciicast version 2 is supported",
            "Поддерживается только asciicast версии 2",
        )
        .into());
    }
    let size = dimensions(
        header["width"]
            .as_u64()
            .ok_or(text("Missing width", "Не указана ширина"))?,
        header["height"]
            .as_u64()
            .ok_or(text("Missing height", "Не указана высота"))?,
    )?;
    let mut events = Vec::new();
    let mut previous = 0.0;
    let mut finished = false;
    for (index, line) in lines.enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(text("Cancelled", "Отменено").into());
        }
        let value: serde_json::Value = serde_json::from_str(line).map_err(|err| {
            if is_russian() {
                format!("Некорректное событие в строке {}: {err}", index + 2)
            } else {
                format!("Invalid event on line {}: {err}", index + 2)
            }
        })?;
        if finished {
            return Err(text(
                "Unexpected data after recording exit metadata",
                "После метаданных завершения записи обнаружены лишние данные",
            )
            .into());
        }
        // KorTerm/korec append an exit-code object, not a timed asciicast event.
        if let Some(metadata) = value.as_object() {
            if metadata.len() == 1
                && metadata
                    .get("exit")
                    .and_then(|v| v.as_i64())
                    .is_some_and(|code| i32::try_from(code).is_ok())
            {
                finished = true;
                continue;
            }
            return Err(text(
                "Invalid recording exit metadata",
                "Некорректные метаданные завершения записи",
            )
            .into());
        }
        if events.len() >= MAX_EVENTS {
            return Err(text(
                "Too many recording events",
                "В записи слишком много событий",
            )
            .into());
        }
        let event = value.as_array().filter(|e| e.len() == 3).ok_or(text(
            "Event must contain time, type and data",
            "Событие должно содержать время, тип и данные",
        ))?;
        let time = event[0]
            .as_f64()
            .filter(|t| t.is_finite() && *t >= previous)
            .ok_or(text(
                "Invalid or decreasing event time",
                "Некорректное или убывающее время события",
            ))?;
        let kind = event[1]
            .as_str()
            .ok_or(text("Invalid event type", "Некорректный тип события"))?;
        let data = event[2]
            .as_str()
            .ok_or(text("Invalid event data", "Некорректные данные события"))?;
        if !matches!(kind, "o" | "i" | "r" | "m") {
            return Err(if is_russian() {
                format!("Неподдерживаемый тип события: {kind}")
            } else {
                format!("Unsupported event type: {kind}")
            });
        }
        if kind == "r" {
            let (w, h) = data.split_once('x').ok_or(text(
                "Invalid resize event",
                "Некорректное событие изменения размера",
            ))?;
            dimensions(
                w.parse()
                    .map_err(|_| text("Invalid resize width", "Некорректная ширина"))?,
                h.parse()
                    .map_err(|_| text("Invalid resize height", "Некорректная высота"))?,
            )?;
        }
        events.push(CastEvent {
            time,
            kind: kind.into(),
            data: data.into(),
        });
        previous = time;
    }
    Ok(ParsedCast { size, events })
}

/// The public recording API currently erases crypto/zstd error types. Do not infer
/// a wrong password from arbitrary archive errors; only offer retry for its explicit
/// (necessarily ambiguous) authentication/corruption message.
fn read_cast(
    session: &Session,
    password: Option<&str>,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(text("Cancelled", "Отменено").into());
    }
    korterm_record::read_session_output(session, password)
}

fn view_session(session: Session, parent: gtk4::Window, _ui: Rc<Ui>) {
    cancel_job();
    let cancel = Arc::new(AtomicBool::new(false));
    JOB.with(|job| *job.borrow_mut() = Some(cancel.clone()));
    let weak = parent.downgrade();
    glib::spawn_future_local(async move {
        let password = if session.encrypted {
            if let Some(env_pw) = korterm_record::env_password() {
                Ok(Some(env_pw))
            } else {
                crate::keyring::lookup_recording_password().await
            }
        } else {
            Ok(None)
        };
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Some(parent) = weak.upgrade() else {
            return;
        };
        match password {
            Ok(Some(password)) => load_preview(session, &parent, Some(password), false, cancel),
            Ok(None) if !session.encrypted => load_preview(session, &parent, None, false, cancel),
            Ok(None) => ask_password(session, &parent, None),
            Err(err) => ask_password(
                session,
                &parent,
                Some(if is_russian() {
                    format!("Хранилище ключей недоступно или разблокировка отменена: {err}")
                } else {
                    format!("Keyring unavailable or unlock cancelled: {err}")
                }),
            ),
        }
    });
}

fn ask_password(session: Session, parent: &gtk4::Window, initial_error: Option<String>) {
    let window = gtk4::Window::builder()
        .title(text("Recording password", "Пароль записи"))
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .resizable(false)
        .default_width(400)
        .build();
    crate::modal::style_window(&window, false);
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    column.set_margin_top(16);
    column.set_margin_bottom(16);
    column.set_margin_start(16);
    column.set_margin_end(16);
    column.set_hexpand(true);
    let entry = gtk4::PasswordEntry::new();
    entry.set_show_peek_icon(true);
    let entry_label = text("Recording password", "Пароль записи");
    entry.set_placeholder_text(Some(entry_label));
    entry.update_property(&[gtk4::accessible::Property::Label(entry_label)]);
    entry.connect_unmap(|entry| entry.set_text(""));
    let remember_label = gtk4::Label::new(Some(text(
        "Save as the recording password in the system keyring (replaces previous)",
        "Сохранить как пароль записей в системном хранилище ключей (заменит прежний)",
    )));
    remember_label.set_wrap(true);
    remember_label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    remember_label.set_max_width_chars(44);
    remember_label.set_xalign(0.0);
    let remember = gtk4::CheckButton::new();
    remember.set_child(Some(&remember_label));
    let error = gtk4::Label::new(initial_error.as_deref());
    error.set_xalign(0.0);
    error.set_wrap(true);
    error.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    error.add_css_class("error");
    error.set_visible(initial_error.is_some());
    let button = gtk4::Button::with_label(text("Open playback", "Открыть воспроизведение"));
    button.set_size_request(26, 28);
    column.append(&entry);
    column.append(&remember);
    column.append(&error);
    column.append(&button);
    window.set_child(Some(&crate::modal::wrap_body(&column)));
    let weak = window.downgrade();
    let parent = parent.downgrade();
    let weak_entry = entry.downgrade();
    let weak_remember = remember.downgrade();
    let submit = Rc::new(move || {
        let (Some(entry), Some(remember)) = (weak_entry.upgrade(), weak_remember.upgrade()) else {
            return;
        };
        let password = zeroize::Zeroizing::new(entry.text().to_string());
        entry.set_text("");
        let save = remember.is_active();
        if let Some(window) = weak.upgrade() {
            window.close();
        }
        if let Some(parent) = parent.upgrade() {
            cancel_job();
            let cancel = Arc::new(AtomicBool::new(false));
            JOB.with(|job| *job.borrow_mut() = Some(cancel.clone()));
            load_preview(session.clone(), &parent, Some(password), save, cancel);
        }
    });
    let click = submit.clone();
    button.connect_clicked(move |_| click());
    // The entry is cleared on every close, including Escape and the titlebar button.
    entry.connect_activate(move |_| submit());
    let clear = entry.downgrade();
    window.connect_close_request(move |_| {
        if let Some(entry) = clear.upgrade() {
            entry.set_text("");
        }
        glib::Propagation::Proceed
    });
    escape_closes(&window);
    window.present();
    entry.grab_focus();
}

fn load_preview(
    session: Session,
    parent: &gtk4::Window,
    password: Option<zeroize::Zeroizing<String>>,
    save: bool,
    cancel: Arc<AtomicBool>,
) {
    if WORKING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        report(
            parent,
            text("Recording worker is busy", "Обработчик записи занят"),
            text(
                "A previous read is finishing. Please try again shortly.",
                "Предыдущее чтение завершается. Повторите попытку через несколько секунд.",
            ),
        );
        return;
    }
    let progress = gtk4::Window::builder()
        .title(text(
            "Reading and validating recording…",
            "Чтение и проверка записи…",
        ))
        .transient_for(parent)
        .destroy_with_parent(true)
        .resizable(false)
        .modal(true)
        .build();
    crate::modal::style_window(&progress, false);
    let stop = gtk4::Button::with_label(text("Cancel", "Отмена"));
    stop.set_margin_top(16);
    stop.set_margin_bottom(16);
    stop.set_margin_start(20);
    stop.set_margin_end(20);
    progress.set_child(Some(&crate::modal::wrap_body(&stop)));
    let weak_progress = progress.downgrade();
    stop.connect_clicked(move |_| {
        if let Some(window) = weak_progress.upgrade() {
            window.close();
        }
    });
    let token = cancel.clone();
    let finished = Rc::new(std::cell::Cell::new(false));
    let done = finished.clone();
    progress.connect_close_request(move |_| {
        if !done.get() {
            token.store(true, Ordering::Relaxed);
        }
        glib::Propagation::Proceed
    });
    escape_closes(&progress);
    progress.present();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let token = cancel.clone();
    let worker_session = session.clone();
    std::thread::spawn(move || {
        struct Release;
        impl Drop for Release {
            fn drop(&mut self) {
                WORKING.store(false, Ordering::Release);
            }
        }
        let _release = Release;
        let result: Result<ParsedCast, String> = (|| {
            if token.load(Ordering::Relaxed) {
                return Err(text("Cancelled", "Отменено").into());
            }
            let raw = zeroize::Zeroizing::new(read_cast(
                &worker_session,
                password.as_deref().map(|p| p.as_str()),
                &token,
            )?);
            let cast = parse_cast(&raw, &token)?;
            Ok(cast)
        })();
        let _ = tx.send((result, password));
    });
    let parent = parent.downgrade();
    glib::spawn_future_local(async move {
        let received = loop {
            if cancel.load(Ordering::Relaxed) {
                progress.close();
                return;
            }
            match rx.try_recv() {
                Ok(result) => break result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    glib::timeout_future(Duration::from_millis(40)).await
                }
                Err(_) => {
                    progress.close();
                    if let Some(parent) = parent.upgrade() {
                        report(
                            &parent,
                            text("Recording worker failed", "Сбой обработчика записи"),
                            text(
                                "The recording worker stopped unexpectedly.",
                                "Обработчик записи неожиданно завершил работу.",
                            ),
                        );
                    }
                    return;
                }
            }
        };
        finished.set(true);
        progress.close();
        let Some(parent) = parent.upgrade() else {
            return;
        };
        let (result, password) = received;
        match result {
            Ok(cast) => {
                let mut save_status = None;
                if save {
                    if let Some(password) = password {
                        match crate::keyring::store_recording_password(&password).await {
                            Ok(()) => {
                                crate::record::set_cached_keyring_password(Some(password));
                                crate::notify_recording_config_changed();
                                save_status = Some(
                                    text(
                                        "Recording password saved in system keyring; previous password replaced.",
                                        "Пароль записей сохранён в системном хранилище ключей; прежний пароль заменён.",
                                    )
                                    .to_string(),
                                )
                            }
                            Err(err) => {
                                save_status = Some(if is_russian() {
                                    format!(
                                        "Предпросмотр загружен, но пароль не сохранён: {err}"
                                    )
                                } else {
                                    format!("Preview loaded, but password was not saved: {err}")
                                })
                            }
                        }
                    }
                }
                if cancel.load(Ordering::Relaxed) { return; }
                let Some(ui) = current_target() else {
                    report(
                        &parent,
                        text("No destination terminal", "Нет целевого терминала"),
                        text(
                            "Open the recordings browser from an available terminal window and try again.",
                            "Откройте окно записей из доступного окна терминала и повторите попытку.",
                        ),
                    );
                    return;
                };
                let subject = session
                    .remote_host
                    .as_deref()
                    .unwrap_or_else(|| text("session", "сеанс"));
                let title = if is_russian() {
                    format!("Воспроизведение: {subject}")
                } else {
                    format!("Playback: {subject}")
                };
                match ui.open_recording(title, cast) {
                    Ok(()) => {
                        ui.window.present();
                        parent.close();
                        if let Some(status) = save_status {
                            report(
                                &ui.window.clone().upcast(),
                                text(
                                    "Recording keyring status",
                                    "Состояние хранилища паролей записей",
                                ),
                                &status,
                            );
                        }
                    }
                    Err(err) => report(
                        &parent,
                        text(
                            "Preview could not be opened",
                            "Не удалось открыть предпросмотр",
                        ),
                        &err,
                    ),
                }
            }
            Err(err) if err == "wrong password, or the recording is corrupted" => ask_password(
                session,
                &parent,
                Some(
                    text(
                        "Authentication failed: the password may be wrong OR encrypted data is damaged. Try another password.",
                        "Ошибка аутентификации: пароль может быть неверным ИЛИ зашифрованные данные повреждены. Попробуйте другой пароль.",
                    )
                    .into(),
                ),
            ),
            Err(err) => report(
                &parent,
                text(
                    "Recording read/archive/format error",
                    "Ошибка чтения, архива или формата записи",
                ),
                &err,
            ),
        }
    });
}

fn report(parent: &gtk4::Window, message: &str, detail: &str) {
    eprintln!("korterm: {message}: {detail}");
    crate::modal::alert(Some(parent), message, detail);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_and_flags_are_explicit_and_have_tooltips() {
        let mut session = Session {
            id: 1,
            start_time: "2026-12-24T13:00:05+03:00".into(),
            end_time: None,
            duration_sec: None,
            duration_effective_sec: None,
            local_host: None,
            remote_host: Some("example.com".into()),
            tty: None,
            path: std::path::PathBuf::from("example.cast"),
            cast_size: None,
            exit_code: None,
            pid: None,
            encrypted: true,
            compressed: true,
        };
        assert_eq!(status_text(&session).1, Some("recording-live"));
        assert!(!status_tooltip(&session).is_empty());

        session.end_time = Some("2026-12-24T13:00:15+03:00".into());
        assert_eq!(status_text(&session).0, "stopped");
        assert_eq!(status_text(&session).1, None);
        assert!(status_tooltip(&session).contains("no exit code"));

        session.exit_code = Some(0);
        assert_eq!(status_text(&session).0, "exit 0");
        assert_eq!(status_text(&session).1, None);
        assert!(status_tooltip(&session).contains('0'));

        session.exit_code = Some(130);
        assert_eq!(status_text(&session).0, "exit 130");
        assert_eq!(status_text(&session).1, Some("recording-failed"));
        assert!(status_tooltip(&session).contains("130"));

        assert_eq!(flags_display(&session).0, "🔒");
        session.compressed = false;
        assert_eq!(flags_display(&session).0, "🔒 raw");
        session.encrypted = false;
        assert_eq!(flags_display(&session).0, "raw");
        session.compressed = true;
        assert_eq!(flags_display(&session).0, "—");
    }

    #[test]
    fn playback_duration_and_status_label_format_cleanly() {
        assert_eq!(format_playback_duration(Duration::from_secs(0)), "00:00");
        assert_eq!(format_playback_duration(Duration::from_secs(75)), "01:15");
        assert_eq!(
            format_playback_duration(Duration::from_secs(3661)),
            "1:01:01"
        );
        let status = ReplayStatus {
            position: Duration::from_secs(4),
            duration: Duration::from_secs(10),
            paused: false,
            finished: false,
            next_event: 1,
        };
        assert_eq!(playback_status_label(status), "Playing · 00:04 / 00:10");
        assert_eq!(
            playback_status_label(ReplayStatus {
                paused: true,
                ..status
            }),
            "Paused · 00:04 / 00:10"
        );
        assert_eq!(
            playback_status_label(ReplayStatus {
                position: Duration::from_secs(10),
                finished: true,
                ..status
            }),
            "Finished · 00:10 / 00:10"
        );
    }

    #[test]
    fn playback_and_recordings_styles_use_contrast_tokens() {
        fn prop(css: &str, selector: &str, key: &str) -> String {
            let start = css.find(selector).unwrap_or_else(|| panic!("{selector}"));
            let open = start + css[start..].find('{').unwrap();
            let end = open + css[open..].find('}').unwrap();
            let block = &css[open + 1..end];
            let needle = format!("{key}:");
            for line in block.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix(&needle) {
                    return rest.trim().trim_end_matches(';').to_string();
                }
            }
            panic!("missing {key} in {selector}");
        }
        fn parse_hex(s: &str) -> [f64; 3] {
            let hex = s.trim_start_matches('#');
            let v = u32::from_str_radix(hex, 16).unwrap_or_else(|_| panic!("bad hex {s}"));
            [
                f64::from((v >> 16) & 0xff) / 255.0,
                f64::from((v >> 8) & 0xff) / 255.0,
                f64::from(v & 0xff) / 255.0,
            ]
        }
        fn luminance(rgb: [f64; 3]) -> f64 {
            let lin = |c: f64| {
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
        }
        fn ratio(a: &str, b: &str) -> f64 {
            let (la, lb) = (luminance(parse_hex(a)), luminance(parse_hex(b)));
            (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
        }

        assert!(STYLE.contains("padding: 0;"));
        assert!(
            PLAYBACK_BAR_STYLE.contains("paned.hosts-shown .playback-bar {\n    margin-left: 2px;")
        );
        assert!(
            PLAYBACK_BAR_STYLE.contains("paned.ai-shown .playback-bar {\n    margin-right: 2px;")
        );
        let hover_pos = PLAYBACK_BAR_STYLE
            .find(".playback-bar button.playback-replay-primary:hover")
            .unwrap();
        let active_pos = PLAYBACK_BAR_STYLE
            .find(".playback-bar button.playback-replay-primary:active")
            .unwrap();
        assert!(active_pos > hover_pos);

        for theme in korterm_render::Theme::builtin() {
            let rec_css = crate::chrome_theme::recolor(STYLE, &theme);
            let bar_css = crate::chrome_theme::recolor(PLAYBACK_BAR_STYLE, &theme);
            let bar_bg = prop(&bar_css, ".playback-bar {", "background-color");
            let badge_bg = prop(
                &bar_css,
                ".playback-bar .playback-badge {",
                "background-color",
            );
            let panel_surfaces = ["#2e3440", "#343b49", "#3b4252", "#434c5e"]
                .map(|hex| crate::chrome_theme::recolor(hex, &theme));
            for (sel, min) in [
                (".recordings-header label {", 4.5),
                (".recordings label.recording-live {", 4.5),
                (".recordings label.recording-failed {", 4.5),
            ] {
                let fg = prop(&rec_css, sel, "color");
                for bg in &panel_surfaces {
                    assert!(
                        ratio(&fg, bg) >= min,
                        "{} {sel}: {fg} on {bg} = {:.2}",
                        theme.name,
                        ratio(&fg, bg)
                    );
                }
            }
            for (fg_sel, bg_val, min) in [
                (".playback-bar .playback-badge-label {", &badge_bg, 4.5),
                (".playback-bar .playback-badge-icon {", &badge_bg, 3.0),
                (".playback-bar .playback-status {", &bar_bg, 4.5),
            ] {
                let fg = prop(&bar_css, fg_sel, "color");
                assert!(
                    ratio(&fg, bg_val) >= min,
                    "{} {fg_sel}: {fg} on {bg_val} = {:.2}",
                    theme.name,
                    ratio(&fg, bg_val)
                );
            }
            for sel in [
                ".playback-bar button,\n.playback-bar button:backdrop {",
                ".playback-bar button:hover {",
                ".playback-bar button:active {",
                ".playback-bar button.playback-replay-primary,\n.playback-bar button.playback-replay-primary:backdrop {",
                ".playback-bar button.playback-replay-primary:hover {",
                ".playback-bar button.playback-replay-primary:active {",
            ] {
                let fg = prop(&bar_css, sel, "color");
                let bg = prop(&bar_css, sel, "background-color");
                assert!(
                    ratio(&fg, &bg) >= 4.5,
                    "{} {sel}: {fg} on {bg} = {:.2}",
                    theme.name,
                    ratio(&fg, &bg)
                );
            }
        }
    }

    #[test]
    fn human_size_matches_korecords_own_steps() {
        assert_eq!(human_size(None), "-");
        assert_eq!(human_size(Some(0)), "0B");
        assert_eq!(human_size(Some(999)), "999B");
        assert_eq!(human_size(Some(1500)), "1.5K");
        assert_eq!(human_size(Some(2_500_000)), "2.5M");
        assert_eq!(human_size(Some(3_200_000_000)), "3.2G");
    }

    #[test]
    fn accepts_optional_exit_footer_without_creating_a_playback_event() {
        let base = "{\"version\":2,\"width\":80,\"height\":24}\n[0,\"o\",\"\\u001b[31mred\"]\n";
        for code in [0, 1, -1, i32::MAX, i32::MIN] {
            let text = format!("{base}{{\"exit\":{code}}}\n");
            let parsed = parse_cast(text.as_bytes(), &AtomicBool::new(false)).unwrap();
            assert_eq!(parsed.events.len(), 1);
            assert_eq!(parsed.events[0].data, "\x1b[31mred");
        }
        assert!(parse_cast(base.as_bytes(), &AtomicBool::new(false)).is_ok());
        for suffix in [
            "{\"exit\":\"0\"}",
            "{\"exit\":null}",
            "{\"exit\":0.5}",
            "{\"exit\":2147483648}",
            "{\"exit\":0,\"extra\":true}",
            "{\"other\":0}",
            "{\"exit\":0}\n{\"exit\":0}",
            "{\"exit\":0}\n[1,\"o\",\"late\"]",
        ] {
            let text = format!("{base}{suffix}\n");
            assert!(
                parse_cast(text.as_bytes(), &AtomicBool::new(false)).is_err(),
                "{suffix}"
            );
        }
    }

    #[test]
    fn completed_writer_archive_opens_through_playback_parser() {
        const CHILD: &str = "KORTERM_FOOTER_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // Keep recording settings entirely inside a separate test process.
            let root = std::env::temp_dir().join(format!(
                "korterm-ui-footer-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&root).unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "recordings::tests::completed_writer_archive_opens_through_playback_parser",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("HOME", root.join("home"))
                .env("XDG_CONFIG_HOME", root.join("config"))
                .env("XDG_DATA_HOME", root.join("xdg-data"))
                .env("KORTERM_RECORDINGS_DATA_DIR", root.join("data"))
                .env_remove("KORTERM_RECORDINGS_PASSWORD")
                .env_remove("KORECORD_DATA_DIR")
                .env_remove("KORECORD_PASSWORD")
                .output()
                .unwrap();
            std::fs::remove_dir_all(&root).unwrap();
            assert!(
                result.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }
        let mut recorder = korterm_record::Recorder::start("footer-test", "footer-tty").unwrap();
        let mut tap = recorder.tap();
        tap.start(korterm_core::Screen {
            size: TermSize::new(80, 24),
            lines: vec!["red".into()],
            cursor: (0, 3),
            ansi: Some("\x1b[31mred".into()),
        });
        tap.output(b"\x1b[0m\r\nfinished");
        recorder.set_exit_code(0);
        drop(tap);
        drop(recorder);
        assert!(korterm_record::wait_for_writers(Duration::from_secs(10)));
        let sessions = korterm_record::list_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        let raw = korterm_record::read_session_output(&sessions[0], None).unwrap();
        assert!(std::str::from_utf8(&raw)
            .unwrap()
            .ends_with("{\"exit\": 0}\n"));
        let parsed = parse_cast(&raw, &AtomicBool::new(false)).unwrap();
        assert_eq!(parsed.events.len(), 2);
        assert_eq!(parsed.events[0].data, "\x1b[31mred");
        assert_eq!(parsed.events[1].data, "\x1b[0m\r\nfinished");
    }

    #[test]
    fn validates_and_preserves_timing_resize_and_bytes() {
        let cast = parse_cast(
            br#"{"version":2,"width":80,"height":24}
[0.1,"o","\u001b[31mred\r\n"]
[0.2,"r","100x30"]
[0.3,"i","input"]
"#,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(cast.size, TermSize::new(80, 24));
        assert_eq!(cast.events[0].data, "\x1b[31mred\r\n");
        assert_eq!(
            cast.events[1],
            CastEvent {
                time: 0.2,
                kind: "r".into(),
                data: "100x30".into()
            }
        );
    }

    #[test]
    fn rejects_excessive_geometry_size_and_event_shapes() {
        assert!(dimensions(1000, 1000).is_err());
        assert!(dimensions(u64::MAX, 1).is_err());
        assert!(parse_cast(&vec![b' '; MAX_CAST + 1], &AtomicBool::new(false)).is_err());
        for event in [
            "[0,\"o\"]",
            "[-1,\"o\",\"x\"]",
            "[0,\"unknown\",\"x\"]",
            "[0,\"o\",42]",
            "[0,\"r\",\"80x0\"]",
        ] {
            let text = format!("{{\"version\":2,\"width\":80,\"height\":24}}\n{event}");
            assert!(parse_cast(text.as_bytes(), &AtomicBool::new(false)).is_err());
        }
    }

    #[test]
    fn rejects_corruption_limits_and_cancellation() {
        for cast in [
            "",
            "{}",
            "{\"version\":3,\"width\":80,\"height\":24}",
            "{\"version\":2,\"width\":0,\"height\":24}",
            "{\"version\":2,\"width\":80,\"height\":24}\n[0,\"r\",\"0x24\"]",
            "{\"version\":2,\"width\":80,\"height\":24}\n[1,\"o\",\"ok\"]\n[0,\"o\",\"bad\"]",
            "{\"version\":2,\"width\":80,\"height\":24}\ninvalid",
        ] {
            assert!(
                parse_cast(cast.as_bytes(), &AtomicBool::new(false)).is_err(),
                "{cast}"
            );
        }
        assert!(parse_cast(b"\xff", &AtomicBool::new(false)).is_err());
        assert!(parse_cast(
            b"{\"version\":2,\"width\":80,\"height\":24}\n[0,\"o\",\"x\"]",
            &AtomicBool::new(true)
        )
        .is_err());
    }
}
