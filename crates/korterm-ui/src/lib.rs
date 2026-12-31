//! GTK4 front end: one window, one terminal rendered through a `GLArea`.

mod ai_highlight;
mod ai_markdown;
mod ai_panel;
mod ai_settings;
mod autostart;
mod chrome;
mod chrome_theme;
mod confirm_overlay;
mod file_manager;
mod find;
mod gl_backend;
mod hosts_dialogs;
mod hosts_panel;
mod i18n;
mod input;
mod keyring;
mod layout;
mod modal;
mod mouse;
mod passwords;
mod paste;
mod paste_dialog;
mod plugins;
mod pointer;
mod prefs;
pub mod profiles;
mod quick_bar;
mod quick_dialogs;
mod record;
mod recordings;
mod session_restore;
mod settings;
mod shortcut;
mod tab_stacks;
mod tab_title;
mod tabler_icons;
mod themes;
mod tray;
mod wayland;
mod window_shape;
mod x11;

pub use gl_backend::prepare_gl_fallback;
use korterm_render::scene::CursorKind;
pub use korterm_render::Theme;
pub use settings::{config_dir, default_path, Settings, SettingsError};
use settings::{CopyOnSelect, CursorStyle};
pub use themes::load as load_themes;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use korterm_core::{Session, SessionEvent, SessionOptions, TermSize};
use korterm_render::atlas::Atlas;
use korterm_render::scene::{self, build_vertices, grid_size, CellPaint, Frame};
use korterm_render::{GlRenderer, Palette};

pub(crate) const APP_ID: &str = "me.r4ven.KorTerm";
/// The raven icon, compiled in for the About dialog.
const APP_LOGO: &[u8] = include_bytes!("../../../data/me.r4ven.KorTerm.png");
/// Font size limits and step for zooming, in points as in the settings.
const MIN_FONT_POINTS: f32 = 4.0;
const MAX_FONT_POINTS: f32 = 72.0;
const ZOOM_STEP_POINTS: f32 = 1.0;

/// Most tabs one window may hold, and the longest title shown for a tab.
const MAX_TABS: usize = 32;
const MAX_TITLE_CHARS: usize = 64;

/// Shortens a title from the shell so a long one cannot stretch the tab strip.
/// File with the session names: one `id`, a tab and the name per line. Sessions are not restored
/// between runs, but their numbers are counted again from 0, so a name goes to the session that
/// takes the same number next time.
fn session_names_path() -> Option<std::path::PathBuf> {
    Some(settings::config_dir()?.join("sessions"))
}

fn load_session_names() -> std::collections::HashMap<usize, String> {
    let Some(text) = session_names_path().and_then(|path| std::fs::read_to_string(path).ok())
    else {
        return std::collections::HashMap::new();
    };
    text.lines()
        .filter_map(|line| {
            let (id, name) = line.split_once('\t')?;
            let name = truncate_title(name.trim());
            (!name.is_empty()).then_some((id.parse().ok()?, name))
        })
        .collect()
}

fn save_session_names(names: &std::collections::HashMap<usize, String>) {
    let Some(path) = session_names_path() else {
        return;
    };
    let mut entries: Vec<_> = names.iter().collect();
    entries.sort();
    let text: String = entries
        .into_iter()
        .map(|(id, name)| format!("{id}\t{}\n", name.replace(['\t', '\n', '\r'], " ")))
        .collect();
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, text));
    if let Err(err) = written {
        eprintln!("korterm: cannot save session names: {err}");
    }
}

fn truncate_title(title: &str) -> String {
    title.chars().take(MAX_TITLE_CHARS).collect()
}

/// Blank space around the grid, in logical pixels, so glyphs that overhang a cell stay visible.
/// Font sizes are in points, as in every desktop terminal. 96 dpi is the GTK default.
const PIXELS_PER_POINT: f32 = 96.0 / 72.0;

/// Pixel size for a point size at the given window scale.
fn font_pixels(points: f32, scale: f32) -> f32 {
    points * PIXELS_PER_POINT * scale
}
/// How often background housekeeping checks run (CWD/SSH titles, recording errors, idle bar).
/// Slightly above `CWD_POLL` (500 ms) so 1 ms timer jitter does not alternate skipped polls.
const MAINTENANCE_POLL_MS: u64 = 520;
/// How often the directories shown in tab names are read, when a template uses them.
const CWD_POLL: Duration = Duration::from_millis(500);
/// Space between a tab row and the panes below it, in logical pixels.
const ROW_GAP: f32 = 2.0;
/// Hit-test slack around a divider, in logical pixels.
const DIVIDER_SLACK: f32 = 3.0;
/// Hard minimum width of a split tab group (logical pixels), wider than `.lower-row`'s minimum box.
const MIN_GROUP_WIDTH_HARD: f32 = 96.0;
/// Preferred minimum width of a split tab group (logical pixels), keeping tab controls usable.
const MIN_GROUP_WIDTH_PREF: f32 = 140.0;
/// Preferred minimum pane height below a group's tab row(s), in logical pixels.
const MIN_GROUP_PANE_HEIGHT: f32 = 48.0;
/// Lines scrolled per mouse wheel notch.
const WHEEL_LINES: f64 = 3.0;
const MAX_WHEEL_LINES: f64 = 10_000.0;

/// Everything the GL callbacks need. Lives on the GTK main thread only.
/// Per-window settings the input and drawing code reads on every event.
#[derive(Clone, Copy)]
struct Behavior {
    copy_on_select: CopyOnSelect,
    trim_trailing_spaces: bool,
    hide_while_typing: bool,
    cursor_blink: bool,
    /// Half period of the cursor blink, in milliseconds.
    cursor_blink_ms: u64,
    link_url: bool,
    /// Colour of the dividers between panes.
    /// Width of the dividers between panes, in device pixels at 1x scale.
    divider_width: f32,
    /// Whether the pane under the pointer shows a scrollbar.
    scrollbar: bool,
    /// Blank space around the text, in logical pixels.
    padding: f32,
    scroll_on_keystroke: bool,
    bell: settings::BellStyle,
}

impl Behavior {
    fn from_settings(settings: &Settings) -> Self {
        Behavior {
            copy_on_select: settings.copy_on_select,
            trim_trailing_spaces: settings.clipboard_trim_trailing_spaces,
            hide_while_typing: settings.mouse_hide_while_typing,
            cursor_blink: settings.cursor_style_blink,
            cursor_blink_ms: u64::from(settings.cursor_blink_interval),
            link_url: settings.link_url,
            divider_width: settings.split_divider_width,
            scrollbar: settings.scrollbar,
            padding: settings.padding as f32,
            scroll_on_keystroke: settings.scroll_on_keystroke,
            bell: settings.bell,
        }
    }
}

/// One shell, identified by an id that stays fixed while other panes come and go.
struct Pane {
    id: usize,
    session: Session,
    /// Font size of this pane, in points. Zooming changes only the focused pane.
    points: f32,
    /// The recording of this pane's output, while it is recorded (see `record`).
    recorder: Option<korterm_record::Recorder>,
    /// Whether its recording failed to start or korec gave up on it; it is not tried again until
    /// it stops being recorded.
    record_failed: bool,
    /// The exit code, once this pane's program has ended and the pane is kept open to show it
    /// (see the `ChildExit` handling in `run`). `None` while the program still runs.
    exited: Option<i32>,
    /// Last shell-reported title, including when this pane was not focused.
    reported_title: Option<String>,
    /// SSH process that owned the reported title; local titles must not name a new SSH job.
    reported_ssh: Option<u32>,
    local_title: Option<String>,
    /// Top row currently shown when a read-only replay grid is taller than the pane viewport.
    /// `None` follows the active bottom of the recorded output automatically.
    replay_view_top: Cell<Option<usize>>,
}

impl Pane {
    fn new(id: usize, session: Session, points: f32) -> Self {
        Self {
            id,
            session,
            points,
            recorder: None,
            record_failed: false,
            exited: None,
            reported_title: None,
            reported_ssh: None,
            local_title: None,
            replay_view_top: Cell::new(None),
        }
    }

    fn has_active_ssh(&self) -> bool {
        self.exited.is_none() && self.session.has_active_ssh()
    }

    fn report_title(&mut self, title: Option<String>, ssh: Option<u32>) -> bool {
        let changed = self.reported_title != title || self.reported_ssh != ssh;
        if ssh.is_none() {
            self.local_title.clone_from(&title);
        }
        self.reported_title = title;
        self.reported_ssh = ssh;
        changed
    }

    fn ssh_window_title(&self, pid: u32, destination: &str) -> String {
        self.reported_title
            .as_deref()
            .filter(|title| !title.is_empty() && self.reported_ssh == Some(pid))
            .unwrap_or(destination)
            .to_string()
    }
}

/// One tab: a set of panes laid out as a tree, with one of them focused.
struct Tab {
    /// Stable runtime identity; tab indices change during drag-and-drop.
    id: u64,
    panes: Vec<Pane>,
    layout: layout::Node,
    active_pane: usize,
    next_pane: usize,
    /// Title from the focused shell, as it last reported it.
    title: String,
    /// Name the user gave the tab. It wins over the template while set.
    custom_title: Option<String>,
    /// Directory of the focused pane's shell, as last polled.
    cwd: Option<std::path::PathBuf>,
    /// Where the focused pane's ssh is connected to, as last polled.
    ssh: Option<String>,
    /// Whether `ssh` was given when the tab was opened and is kept as it is, not polled.
    ssh_pinned: bool,
    /// Non-secret SSH panel lineage, independent of stack membership.
    ssh_group: Option<String>,
    ssh_alias: Option<String>,
    pending_ssh: Option<String>,
    ssh_host: Option<korterm_ssh::Host>,
    /// Colour (`#rrggbb`) of the stripe along the bottom of the tab, for tabs that connect to a
    /// host from the SSH panel: the colour of its group.
    accent: Option<String>,
    /// The saved password of the host this tab connects to, until ssh asks for it (or it is too
    /// old to be the login's).
    password: Option<passwords::PendingPassword>,
    /// A key passphrase descriptor. It contains no secret; lookup starts only at an exact prompt.
    identity_passphrase: Option<passwords::PendingIdentityPassphrase>,
    /// A read-only recording rendered by the normal terminal emulator instead of a live shell.
    playback: bool,
    /// Whether this tab's internal split panes are collapsed to show only `active_pane`.
    zoomed: bool,
    /// Whether the user switched recording on for this tab and its panes.
    record: bool,
}

impl Tab {
    fn new(id: u64, session: Session, points: f32) -> Self {
        Self {
            id,
            panes: vec![Pane::new(0, session, points)],
            layout: layout::Node::leaf(0),
            active_pane: 0,
            next_pane: 1,
            // The local identity, so a tab never shows the application's own name before its
            // shell sets a title.
            title: tab_title::local_identity(),
            custom_title: None,
            cwd: None,
            ssh: None,
            ssh_pinned: false,
            ssh_group: None,
            ssh_alias: None,
            pending_ssh: None,
            ssh_host: None,
            accent: None,
            password: None,
            identity_passphrase: None,
            playback: false,
            zoomed: false,
            record: false,
        }
    }

    fn has_active_ssh(&self) -> bool {
        !self.playback && self.panes.iter().any(Pane::has_active_ssh)
    }

    /// Cache every pane's title; only the focused pane updates the tab's shared title.
    fn report_title(&mut self, id: usize, title: Option<String>) -> bool {
        let Some(pane) = self.panes.iter_mut().find(|pane| pane.id == id) else {
            return false;
        };
        // An empty title (for example from binary output that sets one) means "no title".
        let title = title.filter(|title| !title.trim().is_empty());
        // A reset from the remote shell must not erase the saved local title.
        let ssh = pane.session.ssh_process().map(|(pid, _)| pid);
        let pane_changed = pane.report_title(title.clone(), ssh);
        if self.active_pane != id {
            return false;
        }
        let title = title.unwrap_or_else(tab_title::local_identity);
        let changed = pane_changed || self.title != title;
        self.title = title;
        changed
    }

    fn restore_local_title(&mut self) -> bool {
        let Some(pane) = self
            .panes
            .iter_mut()
            .find(|pane| pane.id == self.active_pane)
        else {
            return false;
        };
        if pane.exited.is_some() || pane.reported_ssh.take().is_none() {
            return false;
        }
        pane.reported_title.clone_from(&pane.local_title);
        self.title = pane
            .local_title
            .clone()
            .unwrap_or_else(tab_title::local_identity);
        true
    }

    /// The name the tab shows: the user's name if there is one, else the `tab-title` template
    /// filled in from the shell's title and directory.
    fn display_title(&self, names: &tab_title::Names) -> String {
        let base = match &self.custom_title {
            Some(name) => name.clone(),
            // The remote shell's own title (`user@host: cwd` on most systems) is trusted as it
            // is, with no guess of ours added to it: our own guess at the ssh login can be wrong
            // (a `~/.ssh/config` alias may set a different user than the local account), and
            // wrapping a title that already names the remote host is only noise. The destination
            // is shown by itself only until the shell sends a title of its own.
            None if self.ssh.is_some() && self.title == tab_title::local_identity() => {
                self.ssh.clone().unwrap_or_default()
            }
            None => names.expand(&self.title, self.cwd.as_deref()),
        };
        // A failed ssh connection stays open to show its error (see the `ChildExit` handling in
        // `run`); the title says so too, in case the error text has scrolled out of view.
        match self
            .panes
            .iter()
            .find(|p| p.id == self.active_pane)
            .and_then(|p| p.exited)
        {
            Some(code) if i18n::is_russian() => {
                format!("{base} — соединение завершено (код {code})")
            }
            Some(code) => format!("{base} — connection ended (exit {code})"),
            None => base,
        }
    }

    fn pane_entry(&self, id: usize) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.id == id)
    }

    fn pane(&self, id: usize) -> Option<&Session> {
        self.pane_entry(id).map(|pane| &pane.session)
    }

    /// The session of the focused pane. A tab always has at least one pane.
    fn active(&self) -> &Session {
        self.pane(self.active_pane)
            .unwrap_or(&self.panes[0].session)
    }
}

/// What a tab that is not an ordinary shell starts with.
#[derive(Default)]
struct NewTab {
    target: tab_stacks::NewTabTarget,
    ssh_host: Option<korterm_ssh::Host>,
    ssh_group: Option<String>,
    ssh_alias: Option<String>,
    /// A name for the tab, as if the user had renamed it.
    title: Option<String>,
    /// Colour of the stripe along its bottom edge.
    accent: Option<String>,
    /// Where it connects to (`user@host`), which the tab keeps showing until ssh ends: for a tab
    /// that was opened as ssh, the poll of the foreground process is no better at guessing the
    /// login than the host's own entry is.
    ssh: Option<String>,
    /// The saved password of the host, to type when ssh asks for it.
    password: Option<passwords::PendingPassword>,
    /// Non-secret binding used for a lazy keyring lookup at an exact OpenSSH prompt.
    identity_passphrase: Option<passwords::PendingIdentityPassphrase>,
}

struct Terminal {
    behavior: Behavior,
    bindings: shortcut::Bindings,
    /// Values the `tab-title` template is filled in with.
    tab_names: tab_title::Names,
    /// When the directories of the tabs were last read from the kernel.
    cwd_polled: Instant,
    /// Settings as last applied, and the themes they refer to.
    settings: Settings,
    themes: Vec<Theme>,
    font: settings::FontSettings,
    tabs: Vec<Tab>,
    /// Next stable runtime tab id; never reused in this window.
    next_tab_id: u64,
    tab_stacks: tab_stacks::StackStore,
    /// Index of the tab shown and receiving input.
    active: usize,
    /// Every tab group except the focused one, whose tabs are in `tabs`.
    groups: Vec<TabGroup>,
    /// Id of the focused group. Keyboard input, search and the context menu act on it.
    focus: usize,
    /// How the groups are arranged over the terminal area. Leaves are group ids.
    arrangement: layout::Node,

    next_group: usize,
    /// Every session of the window. The current one's entry holds only its id.
    workspaces: Vec<Workspace>,
    /// Names the user gave sessions, by session id.
    session_names: std::collections::HashMap<usize, String>,
    /// Sessions the user switched recording on for, by session id.
    recorded_sessions: std::collections::HashSet<usize>,
    /// Position of the current session in `workspaces`.
    current: usize,
    /// Whether a menu is open over the terminal. Its items take the keys, so the cursor is steady.
    popup_open: bool,
    /// Where the pointer is over the terminal area, in device pixels; `None` outside it.
    pointer_at: Option<(f32, f32)>,
    /// Options for opening new tabs, the same as the first one.
    session_options: SessionOptions,
    palette: Palette,
    /// Glyph atlases by font size (see `atlas_key`). Each pane draws with the one for its size.
    atlases: HashMap<u32, Atlas>,
    renderer: Option<GlRenderer>,
    scale: f32,
    /// Font size from settings, restored by Ctrl+0.
    default_points: f32,
    /// Window size in device pixels.
    viewport: [f32; 2],
    /// Whether the blinking cursor is in its visible phase.
    blink_on: bool,
    /// When the current blink phase started.
    blink_started: Instant,
    /// Find-in-scrollback state of the active pane.
    search: find::Search,
    /// Pane under the pointer, which shows its scrollbar.
    hovered_pane: Option<usize>,
    /// Pane and edge where a dragged tab would be split in, shown while the drag hovers there.
    /// Group and edge where a dragged tab would start a new group.
    group_hint: Option<(usize, layout::Side)>,
    /// Pane whose scrollbar is shown, kept while it fades out.
    bar_pane: Option<usize>,
    /// How visible the scrollbar is, from 0 (hidden) to 1 (full).
    bar_alpha: f32,
    /// Whether a fade step timer is running.
    bar_fading: bool,
    /// Whether the pointer is over the scrollbar itself, which brightens its thumb.
    bar_hot: bool,
    /// Whether the scrollbar thumb is being dragged. The bar then stays highlighted and the hand
    /// cursor stays, wherever the pointer goes.
    bar_dragging: Cell<bool>,
    /// Orientation of a divider currently being dragged (`Some(true)` = vertical,
    /// `Some(false)` = horizontal), so the resize cursor stays locked during the drag.
    divider_dragging: Cell<Option<bool>>,
    /// Active primary-button text selection drag, if any.
    selection_drag: Option<pointer::SelectionDrag>,
    /// When the pointer last moved over a pane; the scrollbar fades out a while after that.
    bar_motion_at: Instant,
    /// Latency trace, written when `KORTERM_TRACE` is set: when the last key press reached the
    /// PTY, and when output first arrived after it.
    trace_key: Option<Instant>,
    trace_wakeup: Option<Instant>,
}

/// Whether latency is traced to stderr; read once.
fn trace_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("KORTERM_TRACE").is_some())
}

type Shared = Rc<RefCell<Terminal>>;

/// A pane a paste goes to when it is not the focused one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PasteTarget {
    group: usize,
    tab: usize,
    pane: usize,
}

/// Stable identity of a live paste target captured at action invocation, before async
/// clipboard reads or confirmation dialogs can observe focus, tab, or workspace changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BoundPasteTarget {
    workspace: usize,
    tab_id: u64,
    pane_id: usize,
    identity: u64,
    /// True when the paste targets a pointer-chosen pane (`paste_primary`), false for focused paste.
    pointer_targeted: bool,
}

/// Every open window of the process, in the order they were opened.
type Windows = Rc<RefCell<Vec<Rc<Ui>>>>;

static NEXT_EVENT_WINDOW_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static RECORD_WINDOWS: RefCell<Weak<RefCell<Vec<Rc<Ui>>>>> =
        const { RefCell::new(Weak::new()) };
    static EVENT_WINDOWS: RefCell<HashMap<u64, Weak<Ui>>> = RefCell::new(HashMap::new());
}

fn term_colors(palette: &Palette) -> korterm_core::TermColors {
    korterm_core::TermColors {
        indexed: *palette.indexed(),
        foreground: palette.foreground,
        background: palette.background,
        cursor: palette.cursor,
    }
}

fn live_record_windows() -> Vec<Rc<Ui>> {
    RECORD_WINDOWS.with(|windows| {
        windows
            .borrow()
            .upgrade()
            .map(|list| {
                list.borrow()
                    .iter()
                    .filter(|ui| !ui.quitting.get() && ui.window.application().is_some())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Retries recording and refreshes recording controls across all open windows after recording
/// configuration or keyring credentials change.
pub(crate) fn notify_recording_config_changed() {
    for ui in live_record_windows() {
        ui.retry_recording();
        ui.refresh();
    }
    plugins::refresh_open_record_settings();
}

/// Opens the Session recordings browser for the active terminal window associated with `parent`.
pub(crate) fn open_session_recordings(parent: Option<&gtk4::Window>) {
    let live = live_record_windows();
    let target = parent
        .and_then(|win| {
            let direct_parent = win.transient_for();
            let ancestor = direct_parent
                .as_ref()
                .and_then(|p| p.transient_for())
                .or(direct_parent);
            ancestor.and_then(|owner| {
                live.iter()
                    .find(|ui| ui.window.upcast_ref::<gtk4::Window>() == &owner)
                    .cloned()
            })
        })
        .or_else(|| live.into_iter().next());
    if let Some(ui) = target {
        recordings::open(&ui);
    }
}

impl Terminal {
    fn has_active_replay(&self) -> bool {
        self.all_group_tabs().into_iter().any(|(_, _, tabs)| {
            tabs.iter().any(|tab| {
                tab.playback
                    && tab.panes.iter().any(|pane| {
                        pane.session
                            .replay_status()
                            .is_some_and(|status| !status.paused && !status.finished)
                    })
            })
        })
    }

    /// The session of the visible tab.
    fn session(&self) -> &Session {
        self.tabs[self.active].active()
    }

    /// The pane under device-pixel point `(x, y)`, in whichever group it is, shown or not.
    fn pane_target_at(&self, x: f32, y: f32) -> Option<PasteTarget> {
        let group = self.group_at(x, y)?;
        let (tabs, active) = self.tabs_of(group)?;
        let tab = tabs.get(active)?;
        let area = self
            .group_areas()
            .into_iter()
            .find(|area| area.id == group)?;
        let (panes, _) = self.effective_pane_layout(group, active, tab, area.panes);
        let (pane, _) = panes.into_iter().find(|(_, rect)| rect.contains(x, y))?;
        Some(PasteTarget {
            group,
            tab: active,
            pane,
        })
    }

    fn session_under(&self, x: f32, y: f32) -> Option<&Session> {
        self.session_of(self.pane_target_at(x, y)?)
    }

    /// The focused pane of the visible tab. A tab always has at least one pane.
    fn focused_pane(&self) -> &Pane {
        let tab = &self.tabs[self.active];
        tab.pane_entry(tab.active_pane).unwrap_or(&tab.panes[0])
    }

    /// The live pane for `target`, or the focused pane when `target` is `None`.
    fn live_pane(&self, target: Option<PasteTarget>) -> Option<&Pane> {
        let pane = match target {
            Some(target) => self
                .tabs_ref(target.group)?
                .get(target.tab)?
                .pane_entry(target.pane)?,
            None => self.focused_pane(),
        };
        (pane.exited.is_none() && !pane.session.is_replay()).then_some(pane)
    }

    /// Captures a stable binding to the live pane for `target` (or the focused pane when `None`).
    fn bind_paste_target(&self, target: Option<PasteTarget>) -> Option<BoundPasteTarget> {
        match target {
            Some(target) => {
                let tab = self.tabs_ref(target.group)?.get(target.tab)?;
                let pane = tab.pane_entry(target.pane)?;
                if pane.exited.is_some() || pane.session.is_replay() {
                    return None;
                }
                Some(BoundPasteTarget {
                    workspace: self.current_id(),
                    tab_id: tab.id,
                    pane_id: pane.id,
                    identity: pane.session.identity(),
                    pointer_targeted: true,
                })
            }
            None => {
                let pane = self.live_pane(None)?;
                Some(BoundPasteTarget {
                    workspace: self.current_id(),
                    tab_id: self.tabs[self.active].id,
                    pane_id: pane.id,
                    identity: pane.session.identity(),
                    pointer_targeted: false,
                })
            }
        }
    }

    /// Resolves `bound` only if the same workspace, visible tab, pane, and live session identity
    /// are still active, returning `(tab_index, tab, pane)`.
    fn resolve_bound_target(&self, bound: BoundPasteTarget) -> Option<(usize, &Tab, &Pane)> {
        if self.current_id() != bound.workspace {
            return None;
        }
        if !bound.pointer_targeted {
            let tab = &self.tabs[self.active];
            if tab.id != bound.tab_id || tab.active_pane != bound.pane_id {
                return None;
            }
            let pane = tab.pane_entry(bound.pane_id)?;
            return (pane.exited.is_none()
                && !pane.session.is_replay()
                && pane.session.identity() == bound.identity)
                .then_some((self.active, tab, pane));
        }
        for group in self.arrangement.leaves() {
            let Some((tabs, active)) = self.tabs_of(group) else {
                continue;
            };
            let Some(tab) = tabs.get(active) else {
                continue;
            };
            if tab.id != bound.tab_id {
                continue;
            }
            if tab.zoomed && tab.layout.leaves().len() > 1 && tab.active_pane != bound.pane_id {
                return None;
            }
            let pane = tab.pane_entry(bound.pane_id)?;
            return (pane.exited.is_none()
                && !pane.session.is_replay()
                && pane.session.identity() == bound.identity)
                .then_some((active, tab, pane));
        }
        None
    }

    /// Resolves `bound` only if the same workspace, visible tab, pane, and live session identity
    /// are still active.
    fn resolve_bound_paste(&self, bound: BoundPasteTarget) -> Option<&Pane> {
        self.resolve_bound_target(bound).map(|(_, _, pane)| pane)
    }

    /// Returns `true` when any live (non-exited, non-replay) pane across tabs, split groups, or
    /// workspaces still holds `identity`.
    fn has_live_session(&self, identity: u64) -> bool {
        let in_tabs = |tabs: &[Tab]| {
            tabs.iter().any(|tab| {
                tab.panes.iter().any(|pane| {
                    pane.exited.is_none()
                        && !pane.session.is_replay()
                        && pane.session.identity() == identity
                })
            })
        };
        in_tabs(&self.tabs)
            || self.groups.iter().any(|group| in_tabs(&group.tabs))
            || self
                .workspaces
                .iter()
                .any(|ws| in_tabs(&ws.tabs) || ws.groups.iter().any(|group| in_tabs(&group.tabs)))
    }

    /// Real tab index at visual top-row slot `slot` in group `group`, resolving tab stacks to
    /// their last active tab.
    fn tab_index_at_visual_slot(&self, group: usize, slot: usize) -> Option<usize> {
        let tabs = self.tabs_ref(group)?;
        let ids: Vec<u64> = tabs.iter().map(|tab| tab.id).collect();
        self.tab_stacks
            .top_row(&ids)
            .get(slot)
            .map(|(index, _)| *index)
    }

    /// Moves pane focus only within the active tab, preserving its zoom and stopping at edges.
    /// Returns `(changed, keep_zoom)`, where `keep_zoom` requests resizing after leaving a zoomed pane.
    fn focus_pane_side(&mut self, side: layout::Side) -> (bool, bool) {
        let areas = self.group_areas_unzoomed();
        let active_panes = areas
            .iter()
            .find(|group| group.id == self.focus)
            .map_or_else(
                || layout::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: self.viewport[0],
                    h: self.viewport[1],
                },
                |group| group.panes,
            );
        let intra = {
            let tab = &self.tabs[self.active];
            let (panes, _) = tab.layout.layout(active_panes, self.behavior.divider_width);
            layout::neighbor(&panes, tab.active_pane, side)
        };
        if let Some(id) = intra {
            if id != self.tabs[self.active].active_pane {
                let keep_zoom = self.is_zoomed();
                focus_pane(self, id);
                return (true, keep_zoom);
            }
            return (false, false);
        }
        (false, false)
    }

    /// Moves focus to the adjacent group, preserving each tab's active pane and independent zoom.
    /// Returns `(changed, keep_zoom)` with the source tab's zoom state.
    fn focus_group_side(&mut self, side: layout::Side) -> (bool, bool) {
        if self.arrangement.leaves().len() < 2 {
            return (false, false);
        }
        let full = layout::Rect {
            x: 0.0,
            y: 0.0,
            w: self.viewport[0],
            h: self.viewport[1],
        };
        let (leaves, _) = self.arrangement.layout(full, self.behavior.divider_width);
        let Some(next_group) = layout::neighbor(&leaves, self.focus, side) else {
            return (false, false);
        };
        if next_group == self.focus {
            return (false, false);
        }
        let keep_zoom = self.is_zoomed();
        self.focus_group(next_group);
        (true, keep_zoom)
    }

    /// Cycles through all leaves of the active tab, including panes hidden by zoom.
    /// Returns `(changed, keep_zoom)` with the source tab's zoom state.
    fn step_split(&mut self, delta: isize) -> (bool, bool) {
        let tab = &self.tabs[self.active];
        let splits = tab.layout.leaves();
        if splits.len() < 2 {
            return (false, false);
        }
        let current = tab.active_pane;
        let idx = splits
            .iter()
            .position(|entry| *entry == current)
            .unwrap_or(0);
        let next_idx = (idx as isize + delta).rem_euclid(splits.len() as isize) as usize;
        let next_pane = splits[next_idx];
        if next_pane == current {
            return (false, false);
        }
        let keep_zoom = self.is_zoomed();
        focus_pane(self, next_pane);
        (true, keep_zoom)
    }

    /// The session a paste is aimed at, or `None` if its tab or pane has gone since.
    fn session_of(&self, target: PasteTarget) -> Option<&Session> {
        self.tabs_ref(target.group)?
            .get(target.tab)?
            .pane(target.pane)
    }
}

/// Exit status type returned by [`run`].
pub use gtk4::glib::ExitCode;

/// Configuration retained until the primary application creates its first terminal.
struct Startup {
    active_profile: Rc<RefCell<profiles::ActiveProfile>>,
    behavior: Behavior,
    font: settings::FontSettings,
    palette: Palette,
    options: SessionOptions,
    settings: Settings,
    themes: Vec<Theme>,
}

/// A toggle only hides or shows a window that already exists. On the first invocation it
/// activates the application, which creates the first terminal lazily in the primary process.
fn should_toggle(toggle_requested: bool, has_window: bool) -> bool {
    toggle_requested && has_window
}

fn should_start_hidden(requested: bool, tray_available: bool) -> bool {
    requested && tray_available
}

/// How long `--hidden` waits at startup for the tray to come online before giving up and
/// showing a window instead.
const TRAY_STARTUP_GRACE: Duration = Duration::from_secs(3);

/// Polls `tray_manager` until it reports a tray, or `TRAY_STARTUP_GRACE` runs out, then activates
/// with the window hidden or shown accordingly.
fn wait_for_tray(
    app: gtk4::Application,
    tray_manager: Rc<tray::Manager>,
    start_hidden: Rc<Cell<bool>>,
) {
    let deadline = Instant::now() + TRAY_STARTUP_GRACE;
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let available = tray_manager.available();
        if !available && Instant::now() < deadline {
            return glib::ControlFlow::Continue;
        }
        if !available {
            eprintln!("korterm: --hidden ignored because no tray icon is available");
        }
        start_hidden.set(available);
        app.activate();
        glib::ControlFlow::Break
    });
}

fn should_confirm_exit(confirm_enabled: bool, session_count: usize, has_active_ssh: bool) -> bool {
    confirm_enabled && (session_count > 1 || has_active_ssh)
}

/// Whether a pane whose program just exited should stay open to show its error, instead of
/// closing at once like an ordinary shell. True only for a failed ssh connection: the tab's
/// first pane (`pane_id == 0`, the one the tab was opened with), opened from the SSH panel
/// (`ssh_pinned`), that exited with a non-zero code. A clean exit (code 0, e.g. logging out of
/// the remote shell) closes the tab at once, as a local shell exiting always has.
fn holds_open_on_exit(ssh_pinned: bool, pane_id: usize, code: i32) -> bool {
    ssh_pinned && pane_id == 0 && code != 0
}

fn has_cli_flag(arguments: &[std::ffi::OsString], name: &str) -> bool {
    let flag = format!("--{name}");
    arguments
        .iter()
        .any(|argument| argument == std::ffi::OsStr::new(&flag))
}

fn register_cli_options(app: &gtk4::Application) {
    app.add_main_option(
        "profile",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        i18n::text(
            "Use a named profile or configuration file",
            "Использовать именованный профиль или файл конфигурации",
        ),
        Some(i18n::text("NAME|PATH", "ИМЯ|ПУТЬ")),
    );
    app.add_main_option(
        "toggle",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        i18n::text(
            "Show or hide the running window",
            "Показать или скрыть запущенное окно",
        ),
        None,
    );
    app.add_main_option(
        "quit",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        i18n::text(
            "Close every window and all terminal sessions of the running instance",
            "Закрыть все окна и сеансы терминала запущенного экземпляра",
        ),
        None,
    );
    app.add_main_option(
        "hidden",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        i18n::text(
            "Start without mapping the window (requires a working tray icon)",
            "Запустить без показа окна (требуется работающий значок в трее)",
        ),
        None,
    );
}

/// Forwards `--quit`, `--toggle`, or `--hidden` for an explicit `--profile` target when a primary
/// instance is already running, even if its configuration file is no longer on disk.
pub fn forward_profile_action(
    target: &profiles::ProfileTarget,
    quit_requested: bool,
) -> Option<ExitCode> {
    if gtk4::init().is_err() {
        return None;
    }
    let app_id = profiles::application_id(Some(target));
    let app = gtk4::Application::builder()
        .application_id(&app_id)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    register_cli_options(&app);
    match app.register(None::<&gio::Cancellable>) {
        Ok(()) if app.is_remote() => Some(app.run()),
        Ok(()) if quit_requested => Some(ExitCode::SUCCESS),
        _ => None,
    }
}

pub fn run(
    active_profile: profiles::ActiveProfile,
    mut settings: Settings,
    extra_profiles: Vec<(String, Settings)>,
    themes: &[Theme],
) -> ExitCode {
    // Language is fixed for the lifetime of this process. Preferences stores a new choice for the
    // next launch, so open terminal windows and forms never become partially translated.
    i18n::initialize(settings.language);
    // A terminal emulator sets its own TERM rather than inheriting the ambient one: some
    // terminfo entries (e.g. screen/tmux) define `clear` as "erase below", which alacritty_terminal
    // does not scroll into history, unlike the "erase all" that xterm-like entries use. Inheriting
    // such a TERM loses on-screen output to Ctrl+L.
    // `setup_env` would pick TERM=alacritty when that terminfo is installed here, but ssh passes
    // TERM on, and a host without that entry cannot clear the screen (Ctrl+L only prints a new
    // line) and zsh complains "can't find terminal definition". xterm-256color exists everywhere
    // and its `clear` erases all, so it is set after `setup_env`, which still sets COLORTERM.
    alacritty_terminal::tty::setup_env();
    std::env::set_var("TERM", "xterm-256color");
    // Shortcut keys are parsed with GTK, which must be initialised first. app.run() would do
    // it too, but activation needs the parsed keys when it creates the terminal state.
    if gtk4::init().is_err() {
        eprintln!("korterm: cannot open a display");
        return ExitCode::FAILURE;
    }
    tabler_icons::init();
    // Colours from an old config.yaml become themes first, so every later step sees them.
    // An explicit external --profile file stays isolated from shared user profiles/themes.
    let isolate_external_file = active_profile.explicit_cli
        && matches!(active_profile.target, profiles::ProfileTarget::File(_));
    let mut themes = themes.to_vec();
    let themes_dir = (!isolate_external_file)
        .then(settings::config_dir)
        .flatten()
        .map(|dir| dir.join("themes"));
    match settings.migrate_legacy_colors(&mut themes) {
        Ok(written) => {
            if let Some(dir) = &themes_dir {
                for theme in &written {
                    if let Err(err) = themes::write_user_theme(dir, theme) {
                        eprintln!("korterm: cannot write theme {:?}: {err}", theme.name);
                    }
                }
            }
        }
        Err(err) => {
            eprintln!("korterm: colors in config.yaml cannot be moved to a theme: {err}");
            return ExitCode::FAILURE;
        }
    }
    if !extra_profiles.is_empty() && !isolate_external_file {
        if let Some(dir) = settings::config_dir() {
            let written = profiles::materialize_legacy_profiles(&dir, extra_profiles, &mut themes);
            if let Some(dir) = &themes_dir {
                for theme in &written {
                    if let Err(err) = themes::write_user_theme(dir, theme) {
                        eprintln!("korterm: cannot write theme {:?}: {err}", theme.name);
                    }
                }
            }
        }
    }
    let behavior = Behavior::from_settings(&settings);
    let palette = match settings.resolved_palette(&themes) {
        Ok(palette) => palette,
        Err(err) => {
            eprintln!("korterm: {err}");
            return ExitCode::FAILURE;
        }
    };
    let font = settings.font.clone();
    let mut options = local_session_options(&settings);
    options.colors = Some(term_colors(&palette));
    let app_id = profiles::application_id(
        active_profile
            .explicit_cli
            .then_some(&active_profile.target),
    );
    gl_backend::ensure_gl_backend(
        &app_id,
        has_cli_flag(&std::env::args_os().collect::<Vec<_>>(), "quit"),
    );
    let tray_profile_name = active_profile.display_name();
    let active_profile = Rc::new(RefCell::new(active_profile));
    let startup = Rc::new(Startup {
        active_profile,
        behavior,
        font,
        palette,
        options,
        settings: settings.clone(),
        themes: themes.to_vec(),
    });

    // Register and forward command lines before activation can create a PTY. A remote invocation
    // therefore never starts a shell or a second tray item in the forwarding process.
    let app = gtk4::Application::builder()
        .application_id(&app_id)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    register_cli_options(&app);

    // The run stack is the sole strong owner of the current UI. GTK callbacks and tray commands
    // retain only weak references, so they cannot keep terminal sessions alive after shutdown.
    let windows: Windows = Rc::new(RefCell::new(Vec::new()));
    RECORD_WINDOWS.with(|slot| *slot.borrow_mut() = Rc::downgrade(&windows));
    let startup_failed = Rc::new(Cell::new(false));
    let start_hidden = Rc::new(Cell::new(false));
    let (tray_tx, tray_rx) = mpsc::sync_channel(32);
    let tray_manager = Rc::new(tray::Manager::new(tray_tx, &app_id, &tray_profile_name));

    if settings.tray_icon {
        let style = settings.tray_icon_style;
        let badge = settings.tray_badge_color;
        let tray_manager = Rc::downgrade(&tray_manager);
        app.connect_startup(move |_| {
            let Some(tray_manager) = tray_manager.upgrade() else {
                return;
            };
            if let Err(err) = tray_manager.configure(true, style, badge) {
                eprintln!("korterm: system tray is unavailable: {err}");
            }
        });
    }

    {
        let scale = settings.interface_scale;
        app.connect_startup(move |_| {
            settings::apply_interface_scale(scale);
            tabler_icons::set_interface_scale(scale);
        });
    }

    {
        let startup = Rc::clone(&startup);
        let windows = Rc::downgrade(&windows);
        let startup_failed = Rc::clone(&startup_failed);
        let start_hidden = Rc::clone(&start_hidden);
        let tray_manager = Rc::clone(&tray_manager);

        app.connect_activate(move |app| {
            let Some(windows) = windows.upgrade() else {
                return;
            };

            if !activate(
                app,
                &startup,
                &windows,
                start_hidden.replace(false),
                Rc::clone(&tray_manager),
            ) {
                startup_failed.set(true);
                app.quit();
            }
        });
    }

    // One process serves every invocation. --toggle changes visibility; --hidden only affects a
    // new primary instance and is rejected when no StatusNotifier watcher is available.
    {
        let startup_failed = Rc::clone(&startup_failed);
        let start_hidden = Rc::clone(&start_hidden);
        let tray_manager = Rc::clone(&tray_manager);
        let startup = Rc::clone(&startup);
        let windows = Rc::downgrade(&windows);
        app.connect_command_line(move |app, cmdline| {
            let arguments = cmdline.arguments();
            let requested = |name: &str| {
                cmdline.options_dict().contains(name) || has_cli_flag(&arguments, name)
            };
            let toggle = requested("toggle");
            let hidden = requested("hidden");
            let quit = requested("quit");
            let windows = windows.upgrade();
            let has_window = windows
                .as_ref()
                .is_some_and(|windows| !windows.borrow().is_empty());

            // Quitting needs no window: without a running instance this just ends the new one.
            if quit {
                app.quit();
            } else if should_toggle(toggle, has_window) {
                if let Some(windows) = windows.as_ref() {
                    toggle_windows(windows);
                }
            } else if hidden && has_window {
                if let Some(windows) = windows.as_ref() {
                    hide_windows(windows);
                }
            } else if hidden && !tray_manager.available() && startup.settings.tray_icon {
                // The desktop's own tray watcher can still be starting up at login, racing this
                // autostart launch. Give it a little time before showing a window the user asked
                // to keep hidden.
                wait_for_tray(
                    app.clone(),
                    Rc::clone(&tray_manager),
                    Rc::clone(&start_hidden),
                );
            } else {
                let can_start_hidden = should_start_hidden(hidden, tray_manager.available());
                if hidden && !can_start_hidden {
                    eprintln!("korterm: --hidden ignored because no tray icon is available");
                }
                start_hidden.set(can_start_hidden);
                app.activate();
            }

            if startup_failed.get() {
                glib::ExitCode::FAILURE
            } else {
                glib::ExitCode::SUCCESS
            }
        });
    }

    // Tray callbacks run on ksni's D-Bus thread. Block on `recv()` with zero idle CPU and
    // coalesce commands into a bounded queue drained asynchronously on GTK's main loop so no GTK
    // object crosses a thread boundary and bursts cannot flood the main context.
    {
        const TRAY_QUEUE_CAP: usize = 32;
        const TRAY_DRAIN_BATCH: usize = 16;
        let tray_queue = Arc::new(Mutex::new(VecDeque::with_capacity(TRAY_QUEUE_CAP)));
        let tray_pending = Arc::new(AtomicBool::new(false));
        fn schedule_tray_drain(
            queue: Arc<Mutex<VecDeque<kor_desktop::tray::TrayAction>>>,
            pending: Arc<AtomicBool>,
        ) {
            if !pending.swap(true, Ordering::SeqCst) {
                glib::idle_add_once(move || {
                    pending.store(false, Ordering::SeqCst);
                    let (batch, remaining) = {
                        let mut q = queue.lock().unwrap_or_else(|p| p.into_inner());
                        let count = q.len().min(TRAY_DRAIN_BATCH);
                        let batch: Vec<_> = q.drain(..count).collect();
                        let remaining = !q.is_empty();
                        (batch, remaining)
                    };
                    for action in batch {
                        let Some(command) = tray::Command::from_action(action) else {
                            continue;
                        };
                        // Tray commands act on the first window.
                        let target = RECORD_WINDOWS.with(|slot| {
                            slot.borrow()
                                .upgrade()
                                .and_then(|list| list.borrow().first().cloned())
                        });
                        if let Some(ui) = target {
                            ui.handle_tray(command);
                        }
                    }
                    if remaining {
                        schedule_tray_drain(queue, pending);
                    }
                });
            }
        }
        let spawn = std::thread::Builder::new()
            .name("korterm-tray".into())
            .spawn(move || {
                while let Ok(action) = tray_rx.recv() {
                    {
                        let mut q = tray_queue.lock().unwrap_or_else(|p| p.into_inner());
                        if q.len() >= TRAY_QUEUE_CAP {
                            q.pop_front();
                        }
                        q.push_back(action);
                    }
                    schedule_tray_drain(Arc::clone(&tray_queue), Arc::clone(&tray_pending));
                }
            });
        if let Err(err) = spawn {
            eprintln!("korterm: tray bridge unavailable: {err}");
        }
    }

    let exit = app.run();
    for ui in windows.borrow().iter() {
        ui.flush_panel_geometry();
        record::stop_all(&mut ui.terminal.borrow_mut());
    }
    windows.borrow_mut().clear();
    // The writers of the recordings run on threads the exit would cut off mid-write.
    if !korterm_record::wait_for_writers(Duration::from_secs(5)) {
        eprintln!("korterm: some recordings were not written out in time");
    }
    tray_manager.stop();
    if startup_failed.get() {
        ExitCode::FAILURE
    } else {
        exit
    }
}

/// Shows or hides the windows of the process. When any of them is on screen, all of those go.
/// Otherwise the first window opened is shown. The order comes from our list: GTK reorders its
/// own window list whenever a window is shown, which made the target change between presses.
fn hide_windows(windows: &Windows) {
    let all: Vec<Rc<Ui>> = primary_windows(windows);
    for ui in all {
        ui.hide_window();
    }
}

/// The windows that toggling, hiding and the tray act on: the primary one. Other windows are
/// independent of them.
fn primary_windows(windows: &Windows) -> Vec<Rc<Ui>> {
    windows
        .borrow()
        .iter()
        .filter(|ui| ui.primary.get())
        .cloned()
        .collect()
}

/// Minimum time between two toggles, to avoid immediately undoing an accidental repeat.
const TOGGLE_DEBOUNCE: Duration = Duration::from_millis(300);

thread_local! {
    static LAST_TOGGLE: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn toggle_windows(windows: &Windows) {
    let now = Instant::now();
    let recent = LAST_TOGGLE
        .with(|last| last.get())
        .is_some_and(|last| now.duration_since(last) < TOGGLE_DEBOUNCE);
    if recent {
        return;
    }
    LAST_TOGGLE.with(|last| last.set(Some(now)));

    let all: Vec<Rc<Ui>> = primary_windows(windows);
    let visible: Vec<&Rc<Ui>> = all
        .iter()
        .filter(|ui| on_screen(ui.window.upcast_ref()))
        .collect();
    let here: Vec<&Rc<Ui>> = visible
        .iter()
        .copied()
        .filter(|ui| x11::on_current_desktop(ui.window.upcast_ref()))
        .collect();
    if here.is_empty() {
        // Shown on another desktop: it is moved here first, because activating it there would
        // make the window manager switch back to that desktop.
        if let Some(ui) = visible.first() {
            x11::move_to_current_desktop(ui.window.upcast_ref());
            present_window(ui.window.upcast_ref());
        } else if let Some(first) = all.first() {
            first.show_window();
        }
    } else if here.iter().any(|ui| ui.window.is_active()) {
        // Shown and focused: this press hides it.
        for ui in here {
            ui.hide_window();
        }
    } else {
        // Shown but another window has the focus: this press brings it back first.
        present_window(here[0].window.upcast_ref());
    }
}

/// Edge of the logo in the About window, in pixels.
const ABOUT_LOGO_SIZE: i32 = 220;

/// The raven icon as a texture, decoded directly from the compiled-in PNG via `gdk::Texture`
/// so the About dialog stays independent of the icon theme and avoids spawning `glycin`.
fn app_logo() -> Option<gtk4::gdk::Texture> {
    kor_ui::icons::decode_embedded_png(APP_LOGO).ok()
}

/// Shows the window and gives it focus. Muffin only restores a minimized window for an
/// activation that carries a user timestamp, so on X11 the current server time is passed.
/// Without it (tray clicks arrive outside any GTK event) `present` would only flash the window.
fn present_window(window: &gtk4::Window) {
    use gtk4::prelude::*;

    let server_time = window
        .surface()
        .and_then(|surface| surface.downcast::<gdk4_x11::X11Surface>().ok())
        .map(|surface| gdk4_x11::x11_get_server_time(&surface))
        .filter(|&time| time != 0);
    // The window goes to the desktop the user is on before it is mapped, so the window manager
    // shows it there rather than switching to the desktop it was hidden on.
    x11::assign_current_desktop(window);
    window.set_visible(true);
    match server_time {
        Some(time) => window.present_with_time(time),
        None => window.present(),
    }
}

/// Whether the window is shown to the user. A minimized window is still visible to GTK, so
/// checking visibility alone would hide it on a tray click instead of restoring it.
fn on_screen(window: &gtk4::Window) -> bool {
    use gtk4::gdk;

    let minimized = window
        .surface()
        .and_then(|surface| surface.downcast::<gdk::Toplevel>().ok())
        .is_some_and(|toplevel| toplevel.state().contains(gdk::ToplevelState::MINIMIZED));
    window.is_visible() && !minimized
}

fn activate(
    app: &gtk4::Application,
    startup: &Startup,
    windows: &Windows,
    start_hidden: bool,
    tray_manager: Rc<tray::Manager>,
) -> bool {
    // A second activation shows a terminal window, not an auxiliary ApplicationWindow such as
    // the recordings browser.
    if let Some(ui) = windows.borrow().first() {
        present_window(ui.window.upcast_ref());
        return true;
    }
    open_window(app, startup, windows, tray_manager, true, start_hidden)
}

/// Creates a window with one tab and one session. `primary` marks the first window of the
/// process: only it may start hidden.
/// Makes the window's own parts (tab strip, panels, bars) follow the active profile's theme.
fn follow_theme(themes: &[korterm_render::Theme], settings: &Settings) {
    chrome_theme::set_native_frame(settings.native_window_frame);
    if let Some(theme) = korterm_render::Theme::find(themes, &settings.theme) {
        chrome_theme::set_theme(theme, settings.interface_colors);
    }
}

fn open_window(
    app: &gtk4::Application,
    startup: &Startup,
    windows: &Windows,
    tray_manager: Rc<tray::Manager>,
    primary: bool,
    start_hidden: bool,
) -> bool {
    follow_theme(&startup.themes, &startup.settings);
    let area = gtk4::GLArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_focusable(true);
    // GTK4 rotates GtkGLArea's recycled texture pool on every snapshot before checking
    // `needs_render || auto_render`; leaving auto_render disabled makes snapshot-only
    // repaints (e.g. popover hover) display stale textures from earlier frames.
    area.set_auto_render(true);
    area.set_use_es(false);
    area.set_required_version(3, 3);
    area.set_cursor(pointer_cursor().as_ref());

    let chrome = chrome::Chrome::new();
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let find_bar = find::Bar::new();
    // The tab rows of the groups are laid over the terminal area.
    chrome.rows_layer.set_child(Some(&area));
    column.add_css_class("terminal-column");
    column.append(&find_bar.widget);
    column.append(&chrome.rows_layer);
    // The quick commands bar runs under the terminal, not under the host panel.
    let quick = quick_bar::QuickBar::new();
    column.append(&quick.widget);

    let root = gtk4::Overlay::new();
    root.set_hexpand(true);
    root.set_child(Some(&column));
    root.add_overlay(&chrome.floating);
    let hosts = hosts_panel::HostsPanel::new();
    // The host panel and the terminal side by side, with a handle between them to drag.
    let body = gtk4::Paned::new(gtk4::Orientation::Horizontal);
    body.add_css_class("terminal-column");
    // While the host panel is open, the bars beside it keep a smaller margin on that side: the
    // gap between the panel and the bars then equals the margin on the window's other edge.
    // The panel's own flag is read, not `is_visible`: that one is also false while the window is
    // not shown yet, and a panel restored at startup is made visible before the window is.
    {
        let body = body.clone();
        let sync = move |panel: &gtk4::Widget| {
            if panel.property::<bool>("visible") {
                body.add_css_class("hosts-shown");
            } else {
                body.remove_css_class("hosts-shown");
            }
        };
        sync(hosts.widget.upcast_ref());
        hosts
            .widget
            .connect_visible_notify(move |panel| sync(panel.upcast_ref()));
    }
    body.set_start_child(Some(&hosts.widget));
    body.set_end_child(Some(&root));
    body.set_resize_start_child(false);
    body.set_resize_end_child(true);
    body.set_shrink_start_child(false);
    body.set_shrink_end_child(false);
    body.set_position(hosts_panel::DEFAULT_WIDTH);
    body.set_wide_handle(true);

    // The assistant occupies a separate right-hand pane and never overlays the terminal.
    let ai = ai_panel::AiPanel::new();
    let outer = gtk4::Paned::new(gtk4::Orientation::Horizontal);
    outer.add_css_class("terminal-column");
    outer.set_hexpand(true);
    outer.set_vexpand(true);
    {
        let outer = outer.clone();
        let sync = move |panel: &gtk4::Widget| {
            if panel.property::<bool>("visible") {
                outer.add_css_class("ai-shown");
            } else {
                outer.remove_css_class("ai-shown");
            }
        };
        sync(ai.widget.upcast_ref());
        ai.widget
            .connect_visible_notify(move |panel| sync(panel.upcast_ref()));
    }
    outer.set_start_child(Some(&body));
    outer.set_end_child(Some(&ai.widget));
    outer.set_resize_start_child(true);
    outer.set_resize_end_child(false);
    outer.set_shrink_start_child(false);
    outer.set_shrink_end_child(false);
    outer.set_wide_handle(true);
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title("KorTerm")
        .default_width(960)
        .default_height(600)
        .build();
    if app.application_id().is_some_and(|id| id != APP_ID) {
        // GTK maps the Wayland toplevel with the profile's GApplication ID. Use the installed
        // desktop entry's ID for the compositor without changing D-Bus command routing.
        window.connect_map(wayland::set_desktop_app_id);
    }
    let native_frame = startup.settings.native_window_frame;
    chrome.set_native_frame(native_frame);
    let confirm_root = if native_frame {
        let window_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        window_box.set_hexpand(true);
        window_box.set_vexpand(true);
        window_box.append(&chrome.header);
        window_box.append(&outer);
        confirm_overlay::wrap_window_content(&window, &window_box)
    } else {
        confirm_overlay::wrap_window_content(&window, &outer)
    };
    window.set_child(Some(&window_shape::content(&confirm_root)));
    if !native_frame {
        window.set_titlebar(Some(&chrome.header));
    }
    window_shape::install_with_frame(&window, &chrome.header, native_frame);
    // The desktop is also set when GTK creates the X window, which happens before it is mapped.
    // Connect before realizing `area`, since realizing a child realizes the toplevel window.
    window.connect_realize(|window| x11::assign_current_desktop(window.upcast_ref()));
    quick.set_initially_visible(startup.settings.quick_commands_bar_visible);
    quick.set_enabled(startup.settings.quick_commands);

    // Realizing creates the GL context and resolves scale factor before the first PTY spawn,
    // without mapping the native window. This keeps --hidden flicker-free while avoiding an
    // initial 80x24 -> target-grid resize jump on startup.
    gtk4::prelude::WidgetExt::realize(&area);
    let scale = (area.scale_factor() as f32).max(1.0);
    let mut initial_atlases = HashMap::new();
    let initial_metrics = match load_atlas(&startup.font, startup.font.size, scale) {
        Ok(mut atlas) => {
            atlas.pre_rasterize_common();
            let metrics = atlas.metrics();
            initial_atlases.insert(atlas_key(startup.font.size), atlas);
            Some(metrics)
        }
        Err(err) => {
            eprintln!(
                "korterm: cannot load the font at {} pt: {err}",
                startup.font.size
            );
            None
        }
    };
    let extra_height_for = |measure_width: i32| {
        let csd_title = window_csd_titlebar_height(&window, measure_width);
        let embedded_header = if native_frame {
            let (min, nat, _, _) = chrome
                .header
                .measure(gtk4::Orientation::Vertical, measure_width);
            nat.max(min)
        } else {
            0
        };
        let quick_h = if quick.widget.property::<bool>("visible") {
            let (min, nat, _, _) = quick
                .widget
                .measure(gtk4::Orientation::Vertical, measure_width);
            nat.max(min)
        } else {
            0
        };
        csd_title + embedded_header + quick_h
    };
    let tab_rows_visible = !startup.settings.hide_single_tab_bar;
    let mut initial_options = startup.options.clone();
    if let Some(metrics) = initial_metrics {
        let initial_size = if let Some(grid) = startup.settings.initial_window_grid {
            let (width, height) = initial_grid_size(
                grid,
                metrics,
                scale,
                startup.behavior.padding,
                tab_rows_visible,
            );
            window.set_default_size(width, height + extra_height_for(width));
            TermSize::new(usize::from(grid.columns), usize::from(grid.rows))
        } else {
            let extra_h = extra_height_for(960);
            let area_w = 960.0 * scale;
            let area_h = (600 - extra_h).max(1) as f32 * scale;
            let pad = (startup.behavior.padding * scale).round() * 2.0;
            let row = tab_row_space(scale, tab_rows_visible);
            let (cols, rows) = grid_size(metrics, area_w - pad, area_h - pad - row);
            TermSize::new(cols, rows)
        };
        initial_options.size = Some(initial_size);
        initial_options.cell_size = Some(cell_pixels(metrics));
    }

    let renderer = match create_terminal_renderer(&area) {
        Ok(renderer) => renderer,
        Err(error) => {
            eprintln!("korterm: cannot initialize terminal graphics: {error}");
            window.destroy();
            return false;
        }
    };

    // This is deliberately the first Session creation: activate runs only in the registered
    // primary application, after remote command lines have already been forwarded.
    let allow_session_restore =
        primary && startup.settings.restore_tabs && !startup.active_profile.borrow().explicit_cli;
    let session =
        match session_restore::initial_session(initial_options.clone(), allow_session_restore) {
            Ok(session) => session,
            Err(err) => {
                drop(renderer);
                window.destroy();
                eprintln!("korterm: cannot start shell: {err}");
                return false;
            }
        };
    let terminal: Shared = Rc::new(RefCell::new(Terminal {
        tabs: vec![Tab::new(0, session, startup.font.size)],
        next_tab_id: 1,
        tab_stacks: tab_stacks::StackStore::default(),
        active: 0,
        groups: vec![TabGroup {
            id: 0,
            tabs: Vec::new(),
            active: 0,
        }],
        focus: 0,
        arrangement: layout::Node::leaf(0),
        next_group: 1,
        workspaces: vec![Workspace::slot(0)],
        session_names: load_session_names(),
        recorded_sessions: std::collections::HashSet::new(),
        current: 0,
        popup_open: false,
        pointer_at: None,
        session_options: initial_options,
        default_points: startup.font.size,
        viewport: [0.0; 2],
        font: startup.font.clone(),
        palette: startup.palette.clone(),
        atlases: initial_atlases,
        renderer: Some(renderer),
        scale,
        blink_on: true,
        blink_started: Instant::now(),
        search: find::Search::default(),
        hovered_pane: None,
        group_hint: None,
        bar_pane: None,
        bar_alpha: 0.0,
        bar_fading: false,
        bar_hot: false,
        bar_dragging: Cell::new(false),
        divider_dragging: Cell::new(None),
        selection_drag: None,
        bar_motion_at: Instant::now(),
        trace_key: None,
        trace_wakeup: None,
        behavior: startup.behavior,
        bindings: shortcut::Bindings::from_settings(
            &startup.settings.shortcuts,
            startup.settings.pass_function_keys_to_terminal,
        ),
        tab_names: tab_title::Names::new(&startup.settings.tab_title),
        cwd_polled: Instant::now(),
        settings: startup.settings.clone(),
        themes: startup.themes.clone(),
    }));

    if primary && !startup.active_profile.borrow().explicit_cli {
        terminal.borrow_mut().restore_saved_tabs();
        if let Some(grid) = startup.settings.initial_window_grid {
            let t = terminal.borrow();
            let restored_visible = t.tab_rows_visible();
            if restored_visible != tab_rows_visible {
                if let Some(metrics) = metrics_at(&t, t.default_points) {
                    let (width, height) = initial_grid_size(
                        grid,
                        metrics,
                        t.scale,
                        t.behavior.padding,
                        restored_visible,
                    );
                    window.set_default_size(width, height + extra_height_for(width));
                }
            }
        }
    }
    let ended_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    ended_bar.add_css_class("ended-bar");
    ended_bar.set_halign(gtk4::Align::Center);
    ended_bar.set_valign(gtk4::Align::End);
    ended_bar.set_margin_bottom(16);
    ended_bar.set_visible(false);
    chrome.rows_layer.add_overlay(&ended_bar);
    let event_window_id = NEXT_EVENT_WINDOW_ID.fetch_add(1, Ordering::Relaxed);
    let ui = Rc::new_cyclic(|this| Ui {
        this: this.clone(),
        app: app.clone(),
        terminal: Rc::clone(&terminal),
        window: window.clone(),
        area: area.clone(),
        chrome: chrome.clone(),
        tray_manager: Rc::clone(&tray_manager),
        active_profile: Rc::clone(&startup.active_profile),
        playback_tick_active: Cell::new(false),
        blink_source: Rc::new(RefCell::new(None)),
        record_ui_state: Cell::new(None),
        quitting: Cell::new(false),
        exit_prompt_open: Cell::new(false),
        primary: Cell::new(primary),
        window_was_active: Cell::new(false),
        refresh_pending: Cell::new(false),
        find_bar: find_bar.clone(),
        ended_bar: ended_bar.clone(),
        hosts: hosts.clone(),
        quick: quick.clone(),
        ai: ai.clone(),
        record_error: RefCell::new(None),
        record_error_pending: RefCell::new(None),
        prefs_window: RefCell::new(None),
        windows: Rc::downgrade(windows),
    });
    windows.borrow_mut().push(Rc::clone(&ui));
    RECORD_WINDOWS.with(|slot| *slot.borrow_mut() = Rc::downgrade(windows));
    EVENT_WINDOWS.with(|map| {
        map.borrow_mut().insert(event_window_id, Rc::downgrade(&ui));
    });
    {
        let wakeup_pending = Arc::new(AtomicBool::new(false));
        let event_notifier = korterm_core::EventNotifier::new(move || {
            // `SeqCst` prevents a store-buffer missed wakeup against queue locking on drain.
            if !wakeup_pending.swap(true, Ordering::SeqCst) {
                let pending = Arc::clone(&wakeup_pending);
                // Always schedule asynchronously at idle priority: `MainContext::invoke` runs
                // synchronously on the GTK main thread (re-entering `RefCell`/`Mutex` guards)
                // and uses `G_PRIORITY_DEFAULT`, which would starve redraws under PTY floods.
                glib::idle_add_once(move || {
                    pending.store(false, Ordering::SeqCst);
                    let target = EVENT_WINDOWS.with(|map| {
                        let mut map = map.borrow_mut();
                        let ui = map.get(&event_window_id).and_then(Weak::upgrade);
                        if ui.is_none() {
                            map.remove(&event_window_id);
                        }
                        ui
                    });
                    if let Some(ui) = target {
                        ui.drain_session_events();
                    }
                });
            }
        });
        {
            let mut t = terminal.borrow_mut();
            t.session_options.event_notifier = event_notifier.clone();
            t.session_options.colors = Some(term_colors(&t.palette));
        }
        let t = terminal.borrow();
        for (_, _, tabs) in t.all_group_tabs() {
            for tab in tabs {
                for pane in &tab.panes {
                    pane.session.set_event_notifier(event_notifier.clone());
                }
            }
        }
    }
    ui.build_ended_bar();
    session_restore::attach_restore_controls(&ui);
    {
        ai.attach(Rc::downgrade(&ui), &outer);
        {
            let weak = Rc::downgrade(&ui);
            ai.widget.connect_visible_notify(move |widget| {
                if let Some(ui) = weak.upgrade() {
                    ui.chrome.set_ai_active(widget.get_visible());
                }
            });
            ui.chrome.set_ai_active(ai.widget.get_visible());
        }
        ui.show_ai(startup.settings.ai_assistant);

        let weak = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("ai-save-selection-commands", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() {
                ui.ai.save_selection_as_commands();
            }
        });
        window.add_action(&action);
    }
    {
        let click = gtk4::GestureClick::new();
        click.set_button(1);
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(&ui);
        click.connect_pressed(move |_, _, x, y| {
            if let Some(ui) = weak.upgrade() {
                let picked = ui.window.pick(x, y, gtk4::PickFlags::DEFAULT);
                let in_confirm = picked.as_ref().is_some_and(|w| {
                    let mut cur = Some(w.clone());
                    while let Some(node) = cur {
                        if node.has_css_class("confirm-backdrop") {
                            return true;
                        }
                        cur = node.parent();
                    }
                    false
                });
                if !in_confirm {
                    ai_markdown::clear_selection_except(ui.ai.widget.upcast_ref(), picked.as_ref());
                }
            }
        });
        window.add_controller(click);
    }
    {
        let action = gio::SimpleAction::new("toggle-ai-panel", None);
        let weak = Rc::downgrade(&ui);
        action.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() {
                ui.toggle_ai();
            }
        });
        window.add_action(&action);

        let weak = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("ai-add-selection", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() {
                ui.ai.add_selection_to_draft();
            }
        });
        window.add_action(&action);

        for index in 0..korterm_ai::prompts::MAX_PROMPTS {
            let weak = Rc::downgrade(&ui);
            let action = gio::SimpleAction::new(&format!("ai-prompt-{index}"), None);
            action.connect_activate(move |_, _| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                let Some(path) =
                    settings::config_dir().map(|dir| korterm_ai::prompts::default_path(&dir))
                else {
                    return;
                };
                let library = korterm_ai::prompts::Library::load(&path, i18n::is_russian())
                    .unwrap_or_else(|_| korterm_ai::prompts::Library::defaults(i18n::is_russian()));
                if let Some(prompt) = library.prompts.get(index) {
                    ui.ai.draft_with_prompt(prompt);
                }
            });
            window.add_action(&action);
        }
    }
    {
        hosts.attach(Rc::downgrade(&ui), &body);
        {
            let weak = Rc::downgrade(&ui);
            hosts.widget.connect_visible_notify(move |widget| {
                if let Some(ui) = weak.upgrade() {
                    ui.chrome.set_hosts_active(widget.get_visible());
                }
            });
        }
        ui.show_hosts_manager(startup.settings.ssh_manager);
        if startup.settings.ssh_manager && startup.settings.ssh_manager_panel_visible {
            hosts.widget.set_visible(true);
        }
        ui.chrome.set_hosts_active(hosts.widget.get_visible());
        let weak = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("toggle-hosts", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() {
                ui.toggle_hosts();
            }
        });
        window.add_action(&action);
    }
    {
        quick.attach(Rc::downgrade(&ui), &column);
        {
            let weak = Rc::downgrade(&ui);
            quick.widget.connect_visible_notify(move |widget| {
                if let Some(ui) = weak.upgrade() {
                    ui.chrome.set_quick_active(widget.get_visible());
                }
            });
        }
        let weak = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("toggle-quick-bar", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() {
                ui.toggle_quick_bar();
            }
        });
        window.add_action(&action);
        ui.show_quick_bar(startup.settings.quick_commands);
        ui.chrome.set_quick_active(quick.widget.get_visible());
    }
    {
        // Toggles of the record button's menu. Their state is set from the focused tab and
        // session (`show_record_state`).
        for (name, run) in [("record-tab", 0), ("record-session", 1), ("record-all", 2)] {
            let weak = Rc::downgrade(&ui);
            let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
            action.connect_activate(move |_, _| {
                if let Some(ui) = weak.upgrade() {
                    match run {
                        0 => ui.toggle_record_tab(),
                        1 => ui.toggle_record_session(),
                        _ => ui.toggle_record_all(),
                    }
                }
            });
            window.add_action(&action);
        }
        ui.show_recording(startup.settings.session_recording);
    }
    {
        let weak = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("show-recordings", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = weak.upgrade() {
                recordings::open(&ui);
            }
        });
        window.add_action(&action);
    }
    // Split and new-tab actions shared with the terminal's context menu.
    for (name, run) in [("split-side", 0), ("split-stack", 1), ("new-tab", 2)] {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                match run {
                    0 => ui.split(true),
                    1 => ui.split(false),
                    _ => ui.new_tab(),
                }
            }
        });
        window.add_action(&action);
    }
    {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("kill-pane", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.kill_pane();
            }
        });
        window.add_action(&action);
    }
    {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("clear-scrollback", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.clear_scrollback();
            }
        });
        window.add_action(&action);
    }
    {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("toggle-zoom", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.toggle_zoom();
            }
        });
        window.add_action(&action);
    }
    for (name, side) in [
        ("swap-pane-up", layout::Side::Top),
        ("swap-pane-down", layout::Side::Bottom),
        ("swap-pane-left", layout::Side::Left),
        ("swap-pane-right", layout::Side::Right),
    ] {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.swap_pane(side);
            }
        });
        window.add_action(&action);
    }
    {
        // A focus change made by a press in the terminal area redraws the rows.
        let action = gio::SimpleAction::new("refresh-rows", None);
        let ui = Rc::downgrade(&ui);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.refresh_rows();
            }
        });
        window.add_action(&action);
    }
    {
        // Moving a group divider repositions the overlay tab rows to match the new group areas.
        let action = gio::SimpleAction::new("reposition-rows", None);
        let ui = Rc::downgrade(&ui);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.reposition_rows();
            }
        });
        window.add_action(&action);
    }

    {
        // Removed once GTK has finished with the window, not while it is still being destroyed.
        let windows = Rc::downgrade(windows);
        let ui_weak = Rc::downgrade(&ui);
        let id = window.as_ptr() as usize;
        window.connect_destroy(move |_| {
            EVENT_WINDOWS.with(|map| {
                map.borrow_mut().remove(&event_window_id);
            });
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(source) = ui.blink_source.borrow_mut().take() {
                    source.remove();
                }
            }
            let windows = windows.clone();
            glib::idle_add_local_once(move || {
                if let Some(windows) = windows.upgrade() {
                    let mut list = windows.borrow_mut();
                    list.retain(|ui| ui.window.as_ptr() as usize != id);
                    // The window that toggles hands the role to another window, if one is open.
                    if !list.iter().any(|ui| ui.primary.get()) {
                        if let Some(first) = list.first() {
                            first.primary.set(true);
                        }
                    }
                }
            });
        });
    }
    {
        let ui = Rc::downgrade(&ui);
        window.connect_close_request(move |_| {
            let Some(ui) = ui.upgrade() else {
                return glib::Propagation::Proceed;
            };
            ui.handle_window_close()
        });
    }
    {
        let ui = Rc::downgrade(&ui);
        chrome.connect_new_tab(move || {
            if let Some(ui) = ui.upgrade() {
                ui.new_tab();
            }
        });
    }
    {
        let ui = Rc::downgrade(&ui);
        chrome.connect_split_side(move || {
            if let Some(ui) = ui.upgrade() {
                ui.split(true);
            }
        });
    }
    {
        let ui = Rc::downgrade(&ui);
        chrome.connect_split_stack(move || {
            if let Some(ui) = ui.upgrade() {
                ui.split(false);
            }
        });
    }
    {
        let ui = Rc::downgrade(&ui);
        chrome.connect_new_window(move || {
            if let Some(ui) = ui.upgrade() {
                ui.new_window();
            }
        });
    }
    {
        let ui = Rc::downgrade(&ui);
        chrome.connect_find(move || {
            if let Some(ui) = ui.upgrade() {
                ui.toggle_find();
            }
        });
    }
    {
        let on_query = {
            let ui = Rc::downgrade(&ui);
            move || {
                if let Some(ui) = ui.upgrade() {
                    ui.find_query();
                }
            }
        };
        let on_step = {
            let ui = Rc::downgrade(&ui);
            move |forward: bool| {
                if let Some(ui) = ui.upgrade() {
                    ui.find_step(forward);
                }
            }
        };
        let on_close = {
            let ui = Rc::downgrade(&ui);
            move || {
                if let Some(ui) = ui.upgrade() {
                    ui.find_close();
                }
            }
        };
        find_bar.connect(on_query, on_step, on_close);
    }
    {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("merge-groups", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.merge_groups();
            }
        });
        window.add_action(&action);
    }
    {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("preferences", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                prefs::open(&ui);
            }
        });
        window.add_action(&action);
    }
    {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("about", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.show_about();
            }
        });
        window.add_action(&action);
    }
    {
        let ui = Rc::downgrade(&ui);
        let action = gio::SimpleAction::new("quit", None);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                ui.request_exit();
            }
        });
        window.add_action(&action);
    }
    ui.refresh();

    {
        let terminal = Rc::clone(&terminal);
        area.connect_realize(move |area| init_gl_area(area, &terminal));
    }
    {
        let terminal = Rc::clone(&terminal);
        area.connect_unrealize(move |area| {
            area.make_current();
            terminal.borrow_mut().renderer.take();
        });
    }

    {
        let terminal = Rc::clone(&terminal);
        let ui = Rc::downgrade(&ui);
        area.connect_resize(move |area, width, height| {
            if width <= 0 || height <= 0 {
                return;
            }
            let mut t = terminal.borrow_mut();
            let scale = (area.scale_factor() as f32).max(1.0);
            // GTK passes the framebuffer dimensions here, already in device pixels.
            let viewport = [width as f32, height as f32];
            // GTK also emits `resize` with the same dimensions when popovers open or close.
            if scale == t.scale && viewport == t.viewport {
                return;
            }
            if scale != t.scale {
                t.scale = scale;
                t.atlases.clear();
                if let Some(renderer) = t.renderer.as_mut() {
                    renderer.forget_atlases();
                }
            }
            t.viewport = viewport;
            fit_grid(&mut t);
            drop(t);
            if let Some(ui) = ui.upgrade() {
                ui.request_refresh();
            }
            area.queue_render();
        });
    }

    let column_colour = Rc::new(Cell::new(None::<[u8; 3]>));
    let column_style = gtk4::CssProvider::new();
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &column_style,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    {
        let column_style = Rc::new(RefCell::new(column_style));
        let terminal = Rc::clone(&terminal);
        area.connect_render(move |area, _context| {
            let background = {
                let mut t = terminal.borrow_mut();
                draw(&mut t);
                t.palette.background
            };
            // The column holding the terminal takes the terminal's background, so the rounded
            // corners of the bars under it blend into the terminal.
            let key = [background.r, background.g, background.b];
            if column_colour.replace(Some(key)) != Some(key) {
                let weak_area = area.downgrade();
                let column_colour = Rc::clone(&column_colour);
                let column_style = Rc::clone(&column_style);
                // Render runs inside GTK's snapshot: defer style invalidation, and never
                // reload a provider whose computed styles may still be used by that frame.
                glib::idle_add_local_once(move || {
                    let Some(area) = weak_area.upgrade() else {
                        return;
                    };
                    if column_colour.get() != Some(key) {
                        return;
                    }
                    let replacement = gtk4::CssProvider::new();
                    replacement.load_from_data(&format!(
                        ".terminal-column {{ background-color: #{:02x}{:02x}{:02x}; }}",
                        key[0], key[1], key[2]
                    ));
                    let display = area.display();
                    gtk4::style_context_add_provider_for_display(
                        &display,
                        &replacement,
                        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
                    );
                    gtk4::style_context_remove_provider_for_display(
                        &display,
                        &*column_style.borrow(),
                    );
                    *column_style.borrow_mut() = replacement;
                    if area.is_mapped() {
                        area.queue_render();
                    }
                });
            }
            glib::Propagation::Stop
        });
    }

    // Playback tick callbacks are installed on demand by `Ui::ensure_playback_tick` so idle
    // terminal windows never hold `GdkFrameClock` awake.

    let keys = gtk4::EventControllerKey::new();
    keys.set_name(Some("terminal-keys"));
    // Function keys are also taken in the capture phase, before the class bindings GTK tries on
    // every widget between the window and the focus: `GtkPaned` claims F6 and F8 for its handle,
    // and the window claims F10 for its default widget (the focus moves into the title bar when
    // there is none), ahead of a bubble-phase controller on the window. TUI programs need those
    // keys, so they go to the terminal first.
    let function_keys = gtk4::EventControllerKey::new();
    function_keys.set_name(Some("function-keys"));
    function_keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let ui = Rc::downgrade(&ui);
        let terminal = Rc::clone(&terminal);
        let area = area.clone();
        let window = window.clone();
        let handle = Rc::new(
            move |keyval: gdk::Key, keycode: u32, state: gdk::ModifierType| -> glib::Propagation {
                // A text field (the tab rename entry) takes its own keys.
                let Some(ui) = ui.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if confirm_overlay::is_active(&window) {
                    return glib::Propagation::Proceed;
                }
                // Function keys are the exception: they type nothing, and F3 must hide the host
                // list even from its own search field.
                let focus = gtk4::prelude::GtkWindowExt::focus(&window);
                if focus
                    .as_ref()
                    .is_some_and(|w| w.has_css_class("playback-action"))
                {
                    // Let GTK handle button activation and navigation, not terminal input.
                    return glib::Propagation::Proceed;
                }
                let in_text_field = focus
                    .as_ref()
                    .is_some_and(|w| w.is::<gtk4::Editable>() || w.is::<gtk4::TextView>());
                if in_text_field && !shortcut::is_function_key(keyval) {
                    return glib::Propagation::Proceed;
                }
                if area.has_focus()
                    && !ui.quick.interaction_active()
                    && !terminal.borrow().popup_open
                {
                    let status = terminal.borrow().session().replay_status();
                    if let Some(status) = status {
                        let latin = input::latin_keyval(&area.display(), keycode, keyval, state);
                        match playback_key_action(keyval, latin, state) {
                            Some(PlaybackKey::TogglePause) => {
                                if !status.finished {
                                    ui.control_active_playback(PlaybackKey::TogglePause);
                                }
                                return glib::Propagation::Stop;
                            }
                            Some(PlaybackKey::Restart) => {
                                ui.control_active_playback(PlaybackKey::Restart);
                                return glib::Propagation::Stop;
                            }
                            None => {}
                        }
                    }
                }
                // A pane held open to show a failed connection's error (see `ChildExit` handling
                // in `run`) has nothing to send a key to, or to paste into. Typing must not close
                // it: the connection can end while the user types. Enter reconnects, Escape closes
                // the pane, and the buttons over the terminal do the same; other keys do nothing.
                let active_exited = ui.active_ended_pane().is_some();
                // Shortcuts and Ctrl+letter use the Latin key of the hardware key, so they work
                // in every keyboard layout.
                let latin = input::latin_keyval(&area.display(), keycode, keyval, state);
                let action = ui.terminal.borrow().bindings.lookup(latin, state);
                if let Some(action) = action {
                    if ui.can_perform(action) {
                        if !(active_exited && matches!(action, shortcut::Action::Paste)) {
                            ui.perform(action);
                        }
                        return glib::Propagation::Stop;
                    }
                    // A bound navigation key remains an action even without a destination.
                    // Disabled plugins still leave their keys to the focused widget/terminal.
                    if matches!(
                        action,
                        shortcut::Action::NextSplit
                            | shortcut::Action::PreviousSplit
                            | shortcut::Action::NextSession
                            | shortcut::Action::PreviousSession
                    ) {
                        return glib::Propagation::Stop;
                    }
                }
                // A function key that is not a shortcut belongs to the text field it was pressed
                // in, not to the terminal behind it.
                if in_text_field {
                    return glib::Propagation::Proceed;
                }
                // Global shortcuts above do not grant permission to forward raw function keys.
                // Keep capture ahead of GTK's F6/F8/F10 bindings for terminal tab controls only.
                if shortcut::is_function_key(keyval) {
                    let terminal_focus = area.has_focus()
                        || focus.as_ref().is_some_and(|w| {
                            w.is::<gtk4::Button>()
                                && (w.has_css_class("session-tab")
                                    || w.has_css_class("tab-close")
                                    || w.has_css_class("tab-zoom"))
                        });
                    if !terminal_focus
                        || ui.quick.interaction_active()
                        || terminal.borrow().popup_open
                    {
                        return glib::Propagation::Proceed;
                    }
                }
                if active_exited {
                    let no_mods = !state.intersects(
                        gdk::ModifierType::SHIFT_MASK
                            | gdk::ModifierType::CONTROL_MASK
                            | gdk::ModifierType::ALT_MASK
                            | gdk::ModifierType::SUPER_MASK,
                    );
                    if no_mods && (keyval == gdk::Key::Return || keyval == gdk::Key::KP_Enter) {
                        ui.reconnect_active_ended_pane();
                    } else if no_mods && keyval == gdk::Key::Escape {
                        ui.close_active_ended_pane();
                    }
                    return glib::Propagation::Stop;
                }
                // Typing shows the cursor at once, in its solid phase, as the other terminals do.
                {
                    let mut t = terminal.borrow_mut();
                    t.blink_on = true;
                    t.blink_started = Instant::now();
                    if trace_enabled() {
                        // Output that arrives after this key is the echo this trace measures.
                        t.trace_key = Some(Instant::now());
                        t.trace_wakeup = None;
                    }
                }
                ui.sync_cursor_blink(true);
                let t = terminal.borrow();
                let app_cursor = t
                    .session()
                    .with_term(|term| term.mode().contains(TermMode::APP_CURSOR));
                if let Some(bytes) = input::key_bytes(keyval, latin, state, app_cursor) {
                    if let (true, Some(hidden)) = (
                        t.behavior.hide_while_typing,
                        gdk::Cursor::from_name("none", None),
                    ) {
                        area.set_cursor(Some(&hidden));
                    }
                    // Typing jumps back to the live screen, as most terminals do.
                    if t.behavior.scroll_on_keystroke {
                        t.session().scroll(Scroll::Bottom);
                    }
                    t.session().write(bytes);
                    area.queue_render();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            },
        );
        keys.connect_key_pressed({
            let handle = Rc::clone(&handle);
            move |_, keyval, keycode, state| handle(keyval, keycode, state)
        });
        function_keys.connect_key_pressed(move |_, keyval, keycode, state| {
            if shortcut::is_function_key(keyval) {
                handle(keyval, keycode, state)
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    // On the window, not the area: keys must reach the terminal even while a tab button has focus.
    window.add_controller(keys);
    window.add_controller(function_keys);

    let wheel = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    {
        let terminal = Rc::clone(&terminal);
        let area = area.clone();
        wheel.connect_scroll(move |controller, _dx, dy| {
            if !dy.is_finite() {
                return glib::Propagation::Stop;
            }
            let state = controller.current_event_state();
            if state.contains(gdk::ModifierType::CONTROL_MASK) {
                // Ctrl+wheel changes the font size: up enlarges, down shrinks.
                if dy != 0.0 {
                    let mut t = terminal.borrow_mut();
                    let hovered_pane = t
                        .pointer_at
                        .and_then(|(px, py)| pane_at(&t, px, py).map(|(id, _)| id));
                    let points = if dy < 0.0 {
                        hovered_pane
                            .and_then(|id| pane_points(&t, id))
                            .unwrap_or_else(|| focused_points(&t))
                            + ZOOM_STEP_POINTS
                    } else {
                        hovered_pane
                            .and_then(|id| pane_points(&t, id))
                            .unwrap_or_else(|| focused_points(&t))
                            - ZOOM_STEP_POINTS
                    };
                    set_font_points_for_pane(&area, &mut t, points, hovered_pane);
                }
                return glib::Propagation::Stop;
            }
            let selection_target = {
                let mut t = terminal.borrow_mut();
                pointer::resolve_active_selection_target(&mut t)
            };
            if selection_target.is_none()
                && !state.contains(gdk::ModifierType::SHIFT_MASK)
                && dy != 0.0
            {
                let reported = {
                    let t = terminal.borrow();
                    t.pointer_at.and_then(|(px, py)| {
                        if pointer::ui_chrome_at(&t, px, py) {
                            return None;
                        }
                        pointer::mouse_cell_at(&t, px, py).and_then(|(target, row, col)| {
                            let session = t.session_of(target)?;
                            let button = if dy < 0.0 {
                                mouse::Button::WheelUp
                            } else {
                                mouse::Button::WheelDown
                            };
                            mouse::press_bytes(
                                session,
                                button,
                                pointer::mouse_modifiers(state),
                                col,
                                row,
                            )
                            .map(|bytes| (target, bytes))
                        })
                    })
                };
                if let Some((target, bytes)) = reported {
                    if let Some(session) = terminal.borrow().session_of(target) {
                        session.write(bytes);
                    }
                    return glib::Propagation::Stop;
                }
            }
            // Three lines per wheel notch; positive dy scrolls down, toward newer output.
            // The clamp keeps huge deltas from overflowing alacritty's offset arithmetic.
            let lines = (-dy * WHEEL_LINES).clamp(-MAX_WHEEL_LINES, MAX_WHEEL_LINES) as i32;
            if lines != 0 {
                if let Some(target) = selection_target {
                    let mut t = terminal.borrow_mut();
                    if scroll_pane_checked(&t, target, lines) {
                        pointer::sync_selection_after_scroll(&mut t, target);
                        area.queue_render();
                    }
                } else {
                    // The pane under the pointer scrolls, focused or not; focus does not move.
                    let t = terminal.borrow();
                    let target = t
                        .pointer_at
                        .and_then(|(x, y)| t.pane_target_at(x, y))
                        .unwrap_or(PasteTarget {
                            group: t.focus,
                            tab: t.active,
                            pane: t.tabs[t.active].active_pane,
                        });
                    scroll_pane(&t, target, lines);
                    area.queue_render();
                }
            }
            glib::Propagation::Stop
        });
    }
    area.add_controller(wheel);

    // Moving the mouse shows the pointer again after it was hidden while typing.
    let motion = gtk4::EventControllerMotion::new();
    // Last hover cell reported to a program in mode 1003, so motion inside one cell is not repeated.
    let hover_cell = Rc::new(Cell::new(
        None::<(PasteTarget, usize, usize, mouse::Modifiers)>,
    ));
    {
        let area = area.clone();
        let terminal = Rc::clone(&terminal);
        let hover_cell = Rc::clone(&hover_cell);
        motion.connect_motion(move |motion, x, y| {
            // Events from an open menu bubble up here with popup coordinates; they would flip
            // the hovered pane and make the scrollbar flicker.
            if terminal.borrow().popup_open {
                return;
            }
            {
                let mut t = terminal.borrow_mut();
                let scale = t.scale;
                t.pointer_at = Some((x as f32 * scale, y as f32 * scale));
            }
            // Over a divider the pointer shows the direction it resizes in; over a scrollbar it is a
            // hand. The pane under the pointer shows its scrollbar, faded in.
            let (name, hovered, on_bar) = {
                let t = terminal.borrow();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                if t.bar_dragging.get() {
                    ("grabbing", t.hovered_pane, true)
                } else if let Some(vertical) = t.divider_dragging.get() {
                    let name = if vertical { "col-resize" } else { "row-resize" };
                    (name, None, false)
                } else if t.selection_drag.is_some() {
                    ("text", t.hovered_pane, false)
                } else {
                    let hovered = pane_at(&t, px, py).map(|(id, _)| id);
                    let on_bar = t.behavior.scrollbar
                        && hovered
                            .and_then(|id| scrollbar_of(&t, id))
                            .is_some_and(|bar| bar.strip.contains(px, py));
                    // A program that asked for mouse reporting (vim, tmux, htop) owns the pointer:
                    // an arrow, not the text I-beam. Shift bypasses reporting and selects text.
                    let reported = !motion
                        .current_event_state()
                        .contains(gdk::ModifierType::SHIFT_MASK)
                        && t.session_under(px, py).is_some_and(|session| {
                            mouse::reporting(session.with_term(|term| *term.mode()))
                        });
                    let name = pointer_cursor_name(&t, px, py, on_bar, reported);
                    (name, hovered, on_bar)
                }
            };
            area.set_cursor(gdk::Cursor::from_name(name, None).as_ref());
            let hover_changed = {
                let mut t = terminal.borrow_mut();
                t.bar_motion_at = Instant::now();
                let hover_changed = t.hovered_pane != hovered;
                if hover_changed {
                    t.hovered_pane = hovered;
                    if hovered.is_some() {
                        t.bar_pane = hovered;
                    }
                }
                if t.bar_hot != on_bar {
                    t.bar_hot = on_bar;
                    area.queue_render();
                }
                hover_changed
            };
            // Any movement over a pane shows its scrollbar, even when the pane stays the same.
            let fade_needed = {
                let t = terminal.borrow();
                !t.bar_fading && bar_target(&t) != t.bar_alpha
            };
            if hover_changed || fade_needed {
                start_bar_fade(&area, &terminal);
            }
            let state = motion.current_event_state();
            let dragging_ui = {
                let t = terminal.borrow();
                t.bar_dragging.get()
                    || t.divider_dragging.get().is_some()
                    || t.selection_drag.is_some()
            };
            if !dragging_ui
                && !state.intersects(
                    gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::BUTTON1_MASK
                        | gdk::ModifierType::BUTTON2_MASK
                        | gdk::ModifierType::BUTTON3_MASK,
                )
            {
                let modifiers = pointer::mouse_modifiers(state);
                let cell = {
                    let t = terminal.borrow();
                    t.pointer_at.and_then(|(px, py)| {
                        if pointer::ui_chrome_at(&t, px, py) {
                            None
                        } else {
                            pointer::mouse_cell_at(&t, px, py)
                        }
                    })
                };
                match cell {
                    Some((target, row, col)) => {
                        let key = (target, row, col, modifiers);
                        if hover_cell.get() != Some(key) {
                            let bytes = {
                                let t = terminal.borrow();
                                t.session_of(target).and_then(|session| {
                                    mouse::motion_bytes(session, None, modifiers, col, row)
                                })
                            };
                            if let Some(bytes) = bytes {
                                if let Some(session) = terminal.borrow().session_of(target) {
                                    session.write(bytes);
                                }
                                hover_cell.set(Some(key));
                            } else {
                                hover_cell.set(None);
                            }
                        }
                    }
                    None => hover_cell.set(None),
                }
            }
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let area = area.clone();
        motion.connect_leave(move |_| {
            if terminal.borrow().bar_dragging.get()
                || terminal.borrow().divider_dragging.get().is_some()
                || terminal.borrow().selection_drag.is_some()
                || terminal.borrow().popup_open
            {
                return;
            }
            {
                let mut t = terminal.borrow_mut();
                t.hovered_pane = None;
                t.bar_hot = false;
                t.pointer_at = None;
            }
            start_bar_fade(&area, &terminal);
        });
    }
    area.add_controller(motion);

    {
        let ui = Rc::downgrade(&ui);
        window.connect_is_active_notify(move |_| {
            if let Some(ui) = ui.upgrade() {
                ui.sync_cursor_blink(true);
            }
        });
    }

    pointer::install(&area, &column, &window, Rc::clone(&terminal));
    {
        // Calm housekeeping timer (aligned with `CWD_POLL`): scrollbar idle fade, cwd/SSH
        // title polling, recording status/error checks, and a safety net for cursor blink state
        // when popups or the quick-commands bar suppress blinking.
        let ui = Rc::downgrade(&ui);
        glib::timeout_add_local(Duration::from_millis(MAINTENANCE_POLL_MS), move || {
            let Some(ui) = ui.upgrade() else {
                return glib::ControlFlow::Break;
            };
            // The scrollbar fades out once the pointer has been still for a while.
            let fade_needed = {
                let t = ui.terminal.borrow();
                !t.bar_fading && bar_target(&t) != t.bar_alpha
            };
            if fade_needed {
                start_bar_fade(&ui.area, &ui.terminal);
            }
            match poll_tab_directories(&ui.terminal) {
                Some(true) => ui.refresh(),
                // The SSH process may change without changing its destination or cwd.
                Some(false) => ui.refresh_window_title(),
                None => {}
            }
            ui.poll_recording();
            ui.sync_cursor_blink(false);
            glib::ControlFlow::Continue
        });
    }
    ui.sync_cursor_blink(true);
    {
        let ui = Rc::downgrade(&ui);
        glib::idle_add_local_once(move || {
            if let Some(ui) = ui.upgrade() {
                ui.drain_session_events();
            }
        });
    }
    if startup.settings.ai_assistant && startup.settings.ai_assistant_panel_visible {
        ai.show_at_startup();
    }
    if primary && start_hidden && tray_manager.available() {
        window.set_visible(false);
    } else {
        present_window(window.upcast_ref());
        area.grab_focus();
    }
    true
}

/// Everything a tab action needs: the shared state and the widgets to refresh.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RecordUiState {
    enabled: bool,
    always: bool,
    tab: bool,
    session: bool,
    recording: bool,
    all: bool,
}

#[derive(Clone)]
struct Ui {
    /// Weak self-reference used by callbacks owned by this UI's widgets.
    this: Weak<Ui>,
    app: gtk4::Application,
    terminal: Shared,
    window: gtk4::ApplicationWindow,
    area: gtk4::GLArea,
    chrome: chrome::Chrome,
    tray_manager: Rc<tray::Manager>,
    active_profile: Rc<RefCell<profiles::ActiveProfile>>,
    playback_tick_active: Cell<bool>,
    blink_source: Rc<RefCell<Option<glib::SourceId>>>,
    record_ui_state: Cell<Option<RecordUiState>>,
    quitting: Cell<bool>,
    exit_prompt_open: Cell<bool>,
    /// Whether this is the window that `--toggle`, the tray and autostart show and hide. Other
    /// windows are not touched by them.
    primary: Cell<bool>,
    /// Whether the window was active at the last cursor check.
    window_was_active: Cell<bool>,
    /// Set while a `request_refresh` is waiting for the main loop to be free of GTK's own
    /// layout pass; coalesces the many resize signals of one drag into a single rebuild.
    refresh_pending: Cell<bool>,
    find_bar: find::Bar,
    /// Buttons over the terminal for a pane whose ssh ended (see `Pane::exited`).
    ended_bar: gtk4::Box,

    /// The SSH hosts side panel.
    hosts: hosts_panel::HostsPanel,
    /// The quick commands bar under the terminal.
    quick: quick_bar::QuickBar,
    /// Completed command records for optional AI attachment.
    ai: ai_panel::AiPanel,
    /// The last recording error shown, so the same one is not shown again at every refresh.
    record_error: RefCell<Option<String>>,
    /// A recording error waiting for the window to be shown, such as at a hidden start.
    record_error_pending: RefCell<Option<String>>,
    /// Currently open Preferences window owned for this `Ui`, if any.
    prefs_window: RefCell<Option<glib::WeakRef<gtk4::Window>>>,
    /// The list this window belongs to. Weak: the run stack owns the list.
    windows: Weak<RefCell<Vec<Rc<Ui>>>>,
}

impl Ui {
    fn tray_available(&self) -> bool {
        self.tray_manager.available()
    }

    fn drain_session_events(&self) {
        if self.quitting.get() {
            return;
        }
        // Every group and tab is drained, not just the visible ones, so hidden tabs keep their state.
        let batch: Vec<(usize, usize, usize, usize, SessionEvent)> = {
            let t = self.terminal.borrow();
            let mut batch = Vec::new();
            for (ws, group, tabs) in t.all_group_tabs() {
                for (tab_index, tab) in tabs.iter().enumerate() {
                    for pane in &tab.panes {
                        for event in pane.session.try_events() {
                            batch.push((ws, group, tab_index, pane.id, event));
                        }
                    }
                }
            }
            batch
        };
        let mut exited = Vec::new();
        let mut retitled = false;
        for (ws, group, tab, pane, event) in batch {
            match event {
                SessionEvent::Wakeup => {
                    if trace_enabled() {
                        self.terminal
                            .borrow_mut()
                            .trace_wakeup
                            .get_or_insert_with(Instant::now);
                    }
                    self.area.queue_render();
                    self.offer_saved_password(ws, group, tab, pane);
                    self.offer_identity_passphrase(ws, group, tab, pane);
                }
                SessionEvent::Title(title) => {
                    let title = truncate_title(&title);
                    let mut t = self.terminal.borrow_mut();
                    // Only the focused pane names its tab.
                    if let Some(tab_ref) = t
                        .tabs_of_ws_mut(ws, group)
                        .and_then(|tabs| tabs.get_mut(tab))
                    {
                        retitled |= tab_ref.report_title(pane, Some(title));
                    }
                }
                SessionEvent::ResetTitle => {
                    let mut t = self.terminal.borrow_mut();
                    if let Some(tab_ref) = t
                        .tabs_of_ws_mut(ws, group)
                        .and_then(|tabs| tabs.get_mut(tab))
                    {
                        retitled |= tab_ref.report_title(pane, None);
                    }
                }
                SessionEvent::PtyWrite(text) => {
                    let t = self.terminal.borrow();
                    if let Some(session) = t
                        .tabs_of_ws(ws, group)
                        .and_then(|tabs| tabs.get(tab))
                        .and_then(|tab| tab.pane(pane))
                    {
                        session.write(text.into_bytes());
                    }
                }
                SessionEvent::ChildExit(code) => exited.push((ws, group, tab, pane, code)),
                SessionEvent::Bell => {
                    if self.terminal.borrow().behavior.bell == settings::BellStyle::Audible {
                        self.area.display().beep();
                    }
                }
            }
        }
        // Highest group, tab and pane first, so earlier indices stay valid.
        exited.sort_by(|a, b| b.cmp(a));
        for (ws, group, tab, pane, code) in exited {
            // Its recording keeps how the program ended.
            if let Some(recorder) = self
                .terminal
                .borrow_mut()
                .tabs_of_ws_mut(ws, group)
                .and_then(|tabs| tabs.get_mut(tab))
                .and_then(|tab| tab.panes.iter_mut().find(|p| p.id == pane))
                .and_then(|pane| pane.recorder.as_mut())
            {
                recorder.set_exit_code(code);
            }
            let (ssh_pinned, playback) = self
                .terminal
                .borrow()
                .tabs_of_ws(ws, group)
                .and_then(|tabs| tabs.get(tab))
                .map_or((false, false), |tab| (tab.ssh_pinned, tab.playback));
            if playback && pane == 0 {
                // The helper has finished streaming, but its terminal state is the recording
                // the user opened. Keep it as a normal closable tab without an "exited" badge.
            } else if holds_open_on_exit(ssh_pinned, pane, code) {
                let mut t = self.terminal.borrow_mut();
                if let Some(tab_ref) = t
                    .tabs_of_ws_mut(ws, group)
                    .and_then(|tabs| tabs.get_mut(tab))
                {
                    if let Some(pane_ref) = tab_ref.panes.iter_mut().find(|p| p.id == pane) {
                        pane_ref.exited = Some(code);
                        tab_ref.password = None;
                        tab_ref.identity_passphrase = None;
                    }
                }
            } else if !self.remove_pane_of_session(ws, group, tab, pane) {
                // A shell that exits is not a user request to keep an empty hidden process.
                self.close_without_prompt();
                return;
            }
            retitled = true;
        }
        if retitled {
            self.refresh();
        }
    }

    fn ensure_playback_tick(&self) {
        if self.playback_tick_active.get() || !self.terminal.borrow().has_active_replay() {
            return;
        }
        self.playback_tick_active.set(true);
        let weak = self.this.clone();
        let previous = Cell::new(Instant::now());
        self.area.add_tick_callback(move |_, _| {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(previous.replace(now));
            let (advanced, still_playing) = {
                let t = ui.terminal.borrow();
                let mut advanced = false;
                for (_, _, tabs) in t.all_group_tabs() {
                    for tab in tabs {
                        if !tab.playback {
                            continue;
                        }
                        for pane in &tab.panes {
                            let before = pane
                                .session
                                .replay_status()
                                .map(|status| (status.next_event, status.finished));
                            if let Ok(after) = pane.session.advance_replay(elapsed) {
                                if before != Some((after.next_event, after.finished)) {
                                    advanced = true;
                                }
                            }
                        }
                    }
                }
                (advanced, t.has_active_replay())
            };
            if advanced {
                ui.area.queue_render();
            }
            ui.sync_playback_controls();
            if !still_playing {
                ui.playback_tick_active.set(false);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    fn sync_cursor_blink(&self, mut reset: bool) {
        let active = self.window.is_active();
        let (should_blink, redraw, delay) = {
            let mut terminal = self.terminal.borrow_mut();
            // Becoming active starts a new phase: the cursor is solid, then blinks. Without
            // this an old phase ended at once, and a window that flips its activity (a
            // popover opening, or the pointer over its items) made the cursor flicker.
            if active && !self.window_was_active.get() {
                terminal.blink_started = Instant::now();
                terminal.blink_on = true;
                reset = true;
            }
            self.window_was_active.set(active);
            let should_blink = active
                && terminal.behavior.cursor_blink
                && !terminal.popup_open
                && !self.quick.interaction_active()
                && !terminal.focused_pane().session.is_replay();
            if !should_blink {
                let was = terminal.blink_on;
                terminal.blink_on = true;
                (false, !was, Duration::ZERO)
            } else {
                let phase = Duration::from_millis(terminal.behavior.cursor_blink_ms);
                let delay = phase
                    .saturating_sub(terminal.blink_started.elapsed())
                    .max(Duration::from_millis(16));
                (true, false, delay)
            }
        };
        if !should_blink {
            if let Some(source) = self.blink_source.borrow_mut().take() {
                source.remove();
            }
            if redraw {
                self.area.queue_render();
            }
            return;
        }
        if reset || self.blink_source.borrow().is_none() {
            if let Some(source) = self.blink_source.borrow_mut().take() {
                source.remove();
            }
            let weak = self.this.clone();
            let source_id = glib::timeout_add_local_once(delay, move || {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                ui.blink_source.borrow_mut().take();
                let changed = {
                    let active = ui.window.is_active();
                    let mut terminal = ui.terminal.borrow_mut();
                    let should_blink = active
                        && terminal.behavior.cursor_blink
                        && !terminal.popup_open
                        && !ui.quick.interaction_active()
                        && !terminal.focused_pane().session.is_replay();
                    if !should_blink {
                        let was = terminal.blink_on;
                        terminal.blink_on = true;
                        !was
                    } else {
                        let phase = Duration::from_millis(terminal.behavior.cursor_blink_ms);
                        if terminal.blink_started.elapsed() >= phase {
                            terminal.blink_on = !terminal.blink_on;
                            terminal.blink_started = Instant::now();
                            true
                        } else {
                            false
                        }
                    }
                };
                if changed {
                    ui.area.queue_render();
                }
                ui.sync_cursor_blink(false);
            });
            *self.blink_source.borrow_mut() = Some(source_id);
        }
    }

    fn show_window(&self) {
        present_window(self.window.upcast_ref());
        self.area.grab_focus();
    }

    /// Returns keyboard input to the terminal unless another interactive control owns it.
    fn restore_terminal_focus_if_allowed(&self) {
        if !self.window.is_active()
            || self.find_bar.is_open()
            || self.chrome.is_editing()
            || self.quick.interaction_active()
        {
            return;
        }
        if gtk4::prelude::RootExt::focus(&self.window)
            .is_some_and(|widget| widget.is::<gtk4::Editable>() || widget.is::<gtk4::TextView>())
        {
            return;
        }
        self.area.grab_focus();
    }

    fn hide_window(&self) {
        self.window.set_visible(false);
    }

    fn toggle_window(&self) {
        if let Some(windows) = self.windows.upgrade() {
            toggle_windows(&windows);
        }
    }

    /// Toggles visibility regardless of focus: clicking the toolbar button takes focus
    /// away from the search entry before this handler runs.
    fn toggle_find(&self) {
        if self.find_bar.is_open() {
            self.find_close();
        } else {
            self.find_open();
        }
    }

    fn find_open(&self) {
        self.find_bar.open();
        self.find_query();
    }

    /// Searches the active pane again after the text or a switch changed.
    fn find_query(&self) {
        let text = self.find_bar.text();
        let options = self.find_bar.options();
        let outcome = {
            let t = &mut *self.terminal.borrow_mut();
            let owner = owner_of(t);
            let session = t.tabs[t.active].active();
            let outcome = t.search.query(session, owner, &text, options);
            if matches!(outcome, find::Outcome::Found) {
                reveal_replay_search_match(t, owner);
            }
            outcome
        };
        self.find_bar.show(&outcome);
        self.area.queue_render();
    }

    fn find_step(&self, forward: bool) {
        if !self.find_bar.is_open() {
            return;
        }
        let outcome = {
            let t = &mut *self.terminal.borrow_mut();
            let owner = owner_of(t);
            let session = t.tabs[t.active].active();
            let outcome = t.search.step(session, owner, forward);
            if matches!(outcome, find::Outcome::Found) {
                reveal_replay_search_match(t, owner);
            }
            outcome
        };
        self.find_bar.show(&outcome);
        self.area.queue_render();
    }

    fn find_close(&self) {
        self.find_bar.close();
        self.terminal.borrow_mut().search.clear();
        self.area.queue_render();
        self.area.grab_focus();
    }

    fn handle_tray(&self, command: tray::Command) {
        match command {
            tray::Command::Toggle => self.toggle_window(),
            tray::Command::Show => self.show_window(),
            tray::Command::Hide => {
                if let Some(windows) = self.windows.upgrade() {
                    hide_windows(&windows);
                }
            }
            tray::Command::Preferences => {
                self.show_window();
                prefs::open(self);
            }
            tray::Command::About => {
                self.show_window();
                self.show_about();
            }
            tray::Command::Quit => self.request_exit(),
        }
    }

    fn flush_panel_geometry(&self) {
        self.ai.flush_geometry();
        self.hosts.flush_geometry();
    }

    fn handle_window_close(&self) -> glib::Propagation {
        if self.quitting.get() {
            self.flush_panel_geometry();
            return glib::Propagation::Proceed;
        }
        if self.tray_available() {
            self.hide_window();
            return glib::Propagation::Stop;
        }
        if !self.other_windows() {
            self.request_exit();
            return glib::Propagation::Stop;
        }
        // Another window stays open, so this one closes on its own, after its own confirmation.
        let confirm = self.terminal.borrow().settings.confirm_close;
        let sessions = if confirm {
            self.window_session_count()
        } else {
            0
        };
        let has_ssh = confirm && sessions <= 1 && self.window_has_active_ssh();
        if should_confirm_exit(confirm, sessions, has_ssh) {
            let detail = if sessions > 1 {
                i18n::text(
                    "Its terminal sessions will be closed.",
                    "Все сеансы терминала в нём будут закрыты.",
                )
            } else {
                i18n::text(
                    "Its active SSH session will be closed.",
                    "Активный SSH-сеанс в нём будет закрыт.",
                )
            };
            self.ask(
                i18n::text("Close this window?", "Закрыть это окно?"),
                detail,
                i18n::text("Close", "Закрыть"),
                Rc::new(Ui::close_window_now),
            );
            return glib::Propagation::Stop;
        }
        self.flush_panel_geometry();
        session_restore::save_windows_without(self);
        glib::Propagation::Proceed
    }

    /// Terminal sessions in this window.
    fn window_session_count(&self) -> usize {
        self.terminal
            .borrow()
            .all_group_tabs()
            .iter()
            .flat_map(|(_, _, tabs)| tabs.iter())
            .filter(|tab| !tab.playback)
            .map(|tab| tab.panes.len())
            .sum()
    }

    /// Terminal sessions in every window.
    fn session_count(&self) -> usize {
        self.windows.upgrade().map_or(0, |windows| {
            windows
                .borrow()
                .iter()
                .map(|ui| ui.window_session_count())
                .sum()
        })
    }

    /// Whether any live non-playback pane in this window currently runs SSH.
    fn window_has_active_ssh(&self) -> bool {
        self.terminal
            .borrow()
            .all_group_tabs()
            .iter()
            .flat_map(|(_, _, tabs)| tabs.iter())
            .any(Tab::has_active_ssh)
    }

    /// Whether any live non-playback pane across all windows currently runs SSH.
    fn any_window_has_active_ssh(&self) -> bool {
        self.windows.upgrade().map_or_else(
            || self.window_has_active_ssh(),
            |windows| windows.borrow().iter().any(|ui| ui.window_has_active_ssh()),
        )
    }

    /// Whether another window is open besides this one.
    fn other_windows(&self) -> bool {
        self.windows
            .upgrade()
            .is_some_and(|windows| windows.borrow().len() > 1)
    }

    /// Quits KorTerm, closing every window, after confirmation when sessions would be lost.
    fn request_exit(&self) {
        let confirm = self.terminal.borrow().settings.confirm_close;
        let sessions = if confirm { self.session_count() } else { 0 };
        let has_ssh = confirm && sessions <= 1 && self.any_window_has_active_ssh();
        if !should_confirm_exit(confirm, sessions, has_ssh) {
            self.quit_now();
            return;
        }
        let detail = if sessions > 1 {
            i18n::text(
                "All active terminal sessions will be closed.",
                "Все активные сеансы терминала будут закрыты.",
            )
        } else {
            i18n::text(
                "An active SSH session will be closed.",
                "Активный SSH-сеанс будет закрыт.",
            )
        };
        self.ask(
            i18n::text("Exit KorTerm?", "Выйти из KorTerm?"),
            detail,
            i18n::text("Exit", "Выйти"),
            Rc::new(Ui::quit_now),
        );
    }

    /// Closes the window of a shell that exited. Nothing is asked: the session is already gone.
    fn close_without_prompt(&self) {
        if self.other_windows() {
            self.close_window_now();
        } else {
            self.quit_now();
        }
    }

    fn close_window_now(&self) {
        session_restore::save_windows_without(self);
        self.quitting.set(true);
        self.window.close();
    }

    fn quit_now(&self) {
        session_restore::save_windows(self);
        self.quitting.set(true);
        self.app.quit();
    }

    /// Returns `true` when another confirmation dialog or overlay already guards this window.
    fn confirmation_active(&self) -> bool {
        let parent = self.window.upcast_ref();
        confirm_overlay::is_active(&self.window)
            || paste_dialog::is_active(parent)
            || modal::is_command_confirm_active(parent)
            || modal::has_modal_transient(parent)
            || self.exit_prompt_open.get()
    }

    fn present_active_confirmation(&self) {
        let parent = self.window.upcast_ref();
        if confirm_overlay::is_active(&self.window) {
            self.window.present();
            return;
        }
        if !paste_dialog::present_active(parent) && !modal::present_command_confirm(parent) {
            let _ = modal::present_modal_transient(parent);
        }
    }

    /// Asks a question with an editable shell command block, Cancel and `accept` buttons.
    /// Returning `Err(reason)` from `on_accept` keeps the dialog open with an inline error.
    fn ask_command(
        &self,
        text: &str,
        detail: Option<&str>,
        command: &str,
        accept: &str,
        require_non_empty: bool,
        mut on_accept: impl FnMut(&Ui, String) -> Result<(), String> + 'static,
    ) {
        if self.confirmation_active() {
            self.present_active_confirmation();
            return;
        }
        self.exit_prompt_open.set(true);
        let ui_accept = self.this.clone();
        let ui_closed = self.this.clone();
        let (family, points) = {
            let t = self.terminal.borrow();
            (t.font.family.clone(), focused_points(&t))
        };
        modal::confirm_command_checked(
            modal::CommandConfirm {
                parent: Some(self.window.upcast_ref()),
                title: text,
                detail,
                command,
                font: Some((&family, points)),
                cancel_label: i18n::text("Cancel", "Отмена"),
                accept_label: accept,
                style: modal::ConfirmStyle::Primary,
                require_non_empty,
            },
            move |edited| {
                let Some(ui) = ui_accept.upgrade() else {
                    return Err(i18n::text(
                        "The terminal window is no longer available.",
                        "Окно терминала больше недоступно.",
                    )
                    .to_string());
                };
                on_accept(&ui, edited)
            },
            move || {
                if let Some(ui) = ui_closed.upgrade() {
                    ui.exit_prompt_open.set(false);
                }
            },
        );
    }

    /// Asks a question with Cancel and `accept` buttons, and runs `on_accept` on accept.
    fn ask(&self, text: &str, detail: &str, accept: &str, on_accept: Rc<dyn Fn(&Ui)>) {
        if !on_screen(self.window.upcast_ref()) {
            present_window(self.window.upcast_ref());
        }
        if self.confirmation_active() {
            self.present_active_confirmation();
            return;
        }
        self.exit_prompt_open.set(true);
        let ui = self.this.clone();
        // Cancel, Escape and closing the dialog all pass `false`.
        modal::confirm(
            Some(self.window.upcast_ref()),
            text,
            detail,
            i18n::text("Cancel", "Отмена"),
            accept,
            modal::ConfirmStyle::Primary,
            move |accepted| {
                if let Some(ui) = ui.upgrade() {
                    ui.exit_prompt_open.set(false);
                    if accepted {
                        on_accept(&ui);
                    }
                }
            },
        );
    }

    /// Opens another window. It starts from this window's settings and profile, with its own
    /// session and tabs.
    fn new_window(&self) {
        let Some(windows) = self.windows.upgrade() else {
            return;
        };
        let startup = {
            let t = self.terminal.borrow();
            Startup {
                active_profile: Rc::clone(&self.active_profile),
                behavior: t.behavior,
                // The default size, not the current zoom: that is what a new window starts from.
                font: settings::FontSettings {
                    family: t.font.family.clone(),
                    size: t.default_points,
                    line_spacing: t.font.line_spacing,
                    letter_spacing: t.font.letter_spacing,
                },
                palette: t.palette.clone(),
                options: {
                    let mut options = t.session_options.clone();
                    options.colors = Some(term_colors(&t.palette));
                    options.event_notifier = korterm_core::EventNotifier::default();
                    options
                },
                settings: t.settings.clone(),
                themes: t.themes.clone(),
            }
        };
        if !open_window(
            &self.app,
            &startup,
            &windows,
            Rc::clone(&self.tray_manager),
            false,
            false,
        ) {
            modal::alert(
                Some(self.window.upcast_ref()),
                i18n::text("Cannot open terminal", "Не удалось открыть терминал"),
                i18n::text(
                    "Could not initialize graphics or start the shell. See the application log for details.",
                    "Не удалось инициализировать графику или запустить оболочку. Подробности в журнале приложения.",
                ),
            );
        }
    }

    /// A small window with the logo, the name, the links and the license. Its own layout keeps the
    /// logo large and makes the links clickable, which the stock AboutDialog cannot do here.
    fn show_about(&self) {
        let logo = gtk4::Image::from_paintable(app_logo().as_ref());
        logo.set_pixel_size(ABOUT_LOGO_SIZE);
        logo.set_halign(gtk4::Align::Center);

        let name = gtk4::Label::new(Some("Korvus Terminal"));
        name.add_css_class("title-2");
        let version = gtk4::Label::new(Some(&format!(
            "{} {}",
            i18n::text("Version", "Версия"),
            env!("CARGO_PKG_VERSION")
        )));
        version.add_css_class("dim-label");
        let description = gtk4::Label::new(Some(i18n::text(
            "A GPU-accelerated terminal for Linux, written in Rust, with quick commands, an SSH manager, session recording, and AI integration.",
            "GPU-терминал на Rust для Linux с быстрыми командами, SSH-менеджером, записью сессий и AI-интеграцией.",
        )));
        description.set_wrap(true);
        description.set_justify(gtk4::Justification::Center);
        description.set_max_width_chars(46);

        let links = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        links.set_halign(gtk4::Align::Center);
        links.append(&gtk4::LinkButton::with_label(
            "https://git.r4ven.me/apps/korterm",
            "Git",
        ));
        links.append(&gtk4::LinkButton::with_label(
            "https://r4ven.me",
            "r4ven.me",
        ));
        links.append(&gtk4::LinkButton::with_label(
            "https://www.gnu.org/licenses/gpl-3.0.html",
            "GPL-3.0-or-later",
        ));

        let project_links = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        project_links.set_halign(gtk4::Align::Center);
        project_links.append(&gtk4::LinkButton::with_label(
            "https://korterm.r4ven.me",
            i18n::text("Project website", "Сайт проекта"),
        ));
        project_links.append(&gtk4::LinkButton::with_label(
            "https://pkgs.r4ven.me",
            i18n::text("Packages", "Пакеты"),
        ));

        let copyright = gtk4::Label::new(Some("Copyright \u{a9} 2026 Ivan Cherniy"));
        copyright.add_css_class("dim-label");

        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        column.set_margin_top(20);
        column.set_margin_bottom(20);
        column.set_margin_start(32);
        column.set_margin_end(32);
        column.set_halign(gtk4::Align::Center);
        for child in [
            logo.upcast_ref::<gtk4::Widget>(),
            name.upcast_ref(),
            version.upcast_ref(),
            description.upcast_ref(),
            links.upcast_ref(),
            project_links.upcast_ref(),
            copyright.upcast_ref(),
        ] {
            column.append(child);
        }

        let window = gtk4::Window::builder()
            .transient_for(&self.window)
            .modal(true)
            .title(i18n::text(
                "About Korvus Terminal",
                "О программе Korvus Terminal",
            ))
            .resizable(false)
            .child(&modal::wrap_body(&column))
            .build();
        modal::style_window(&window, false);
        modal::install_escape(&window);
        window.present();
    }

    /// Asks for `refresh` once GTK is done with whatever layout pass is running now. The area's
    /// `resize` signal fires from inside the window's own size-allocate, and moving or resizing
    /// a row then (`refresh` → `Chrome::set_rows`) touches a sibling widget before it has an
    /// allocation of its own; GTK skips drawing it for that frame, which is the row blinking out
    /// during a drag. Running from the next idle turn is still before the frame is painted, so
    /// nothing visible is lost, and many resize signals in one drag coalesce into one rebuild.
    fn request_refresh(&self) {
        if self.refresh_pending.replace(true) {
            return;
        }
        let ui = self.this.clone();
        glib::idle_add_local_once(move || {
            if let Some(ui) = ui.upgrade() {
                ui.refresh_pending.set(false);
                ui.refresh();
            }
        });
    }

    /// Redraws the tab strip and the titles from the current tab list.
    fn refresh(&self) {
        // Every change of panes, tabs and sessions ends here, so recordings follow them.
        self.sync_recording();
        let (title, placements) = {
            let mut t = self.terminal.borrow_mut();

            for tab in &mut t.tabs {
                if tab.layout.leaves().len() < 2 {
                    tab.zoomed = false;
                }
            }
            for group in &mut t.groups {
                for tab in &mut group.tabs {
                    if tab.layout.leaves().len() < 2 {
                        tab.zoomed = false;
                    }
                }
            }
            let areas: Vec<Vec<u64>> = t
                .all_group_tabs()
                .iter()
                .map(|(_, _, tabs)| tabs.iter().map(|tab| tab.id).collect())
                .collect();
            t.tab_stacks.prune(&areas);
            let selected: Vec<u64> = t
                .groups
                .iter()
                .filter_map(|group| {
                    t.tabs_of(group.id)
                        .and_then(|(tabs, active)| tabs.get(active))
                        .map(|tab| tab.id)
                })
                .collect();
            for id in selected {
                t.tab_stacks.activate(id);
            }
            fit_grid(&mut t);
            let t = &*t;

            let scale = t.scale;
            let title = t.window_title();
            let placements: Vec<chrome::RowPlacement> = t
                .group_areas()
                .into_iter()
                .filter(|area| area.panes.y > area.area.y)
                .flat_map(|area| {
                    let Some((tabs, active)) = t.tabs_of(area.id) else {
                        return Vec::new();
                    };
                    let ids: Vec<_> = tabs.iter().map(|tab| tab.id).collect();
                    let active_stack = tabs
                        .get(active)
                        .and_then(|tab| t.tab_stacks.stack_of(tab.id));
                    let top = t.tab_stacks.top_row(&ids);
                    let make_row = |entries: Vec<(usize, Option<u64>)>, level: Option<u64>| {
                        let visual_active = entries
                            .iter()
                            .position(|(index, stack)| {
                                *index == active || (stack.is_some() && *stack == active_stack)
                            })
                            .unwrap_or(usize::MAX);
                        let bounds =
                            row_bounds_for_area(t.current_id(), &area, scale, active_stack, level);
                        chrome::RowPlacement {
                            session: bounds.session,
                            group: bounds.group,
                            focused: area.id == t.focus,
                            titles: entries
                                .iter()
                                .map(|(index, stack)| {
                                    stack.and_then(|id| t.tab_stacks.get(id)).map_or_else(
                                        || tabs[*index].display_title(&t.tab_names),
                                        |stack| stack.name.clone(),
                                    )
                                })
                                .collect(),
                            accents: entries
                                .iter()
                                .map(|(index, stack)| {
                                    stack.and_then(|id| t.tab_stacks.get(id)).map_or_else(
                                        || tabs[*index].accent.clone(),
                                        |stack| Some(stack.color.clone()),
                                    )
                                })
                                .collect(),
                            playback: entries
                                .iter()
                                .map(|(index, stack)| {
                                    let tab = &tabs[*index];
                                    (stack.is_none() && tab.playback).then_some(tab.id)
                                })
                                .collect(),
                            splits: entries
                                .iter()
                                .map(|(index, stack)| {
                                    if stack.is_some() {
                                        return chrome::TabSplit::None;
                                    }
                                    Terminal::tab_split(&tabs[*index])
                                })
                                .collect(),
                            indices: entries.iter().map(|(index, _)| *index).collect(),
                            boundaries: entries
                                .iter()
                                .enumerate()
                                .map(|(visual, (index, stack))| {
                                    let first_member = |index: usize, stack: Option<u64>| {
                                        stack
                                            .and_then(|id| t.tab_stacks.get(id))
                                            .and_then(|stack| {
                                                tabs.iter()
                                                    .position(|tab| stack.members.contains(&tab.id))
                                            })
                                            .unwrap_or(index)
                                    };
                                    let before = first_member(*index, *stack);
                                    let after = if level.is_some() {
                                        index + 1
                                    } else {
                                        entries
                                            .get(visual + 1)
                                            .map_or(tabs.len(), |(index, stack)| {
                                                first_member(*index, *stack)
                                            })
                                    };
                                    (before, after)
                                })
                                .collect(),
                            stacks: entries.iter().map(|(_, stack)| *stack).collect(),
                            counts: entries
                                .iter()
                                .map(|(_, stack)| {
                                    stack
                                        .and_then(|id| t.tab_stacks.get(id))
                                        .map_or(1, |stack| stack.members.len())
                                })
                                .collect(),
                            level: bounds.level,
                            active: visual_active,
                            x: bounds.x,
                            y: bounds.y,
                            width: bounds.width,
                            height: bounds.height,
                        }
                    };
                    let mut rows = vec![make_row(top, None)];
                    if let Some(id) = active_stack {
                        let members = ids
                            .iter()
                            .enumerate()
                            .filter(|(_, tab)| t.tab_stacks.stack_of(**tab) == Some(id))
                            .map(|(index, _)| (index, None))
                            .collect();
                        rows.push(make_row(members, Some(id)));
                    }
                    rows
                })
                .collect();
            (title, placements)
        };
        self.window.set_title(Some(&title));
        self.chrome.set_terminal_title(&title);
        self.sync_ended_bar();
        let actions = chrome::TabActions {
            playback: {
                let ui = self.this.clone();
                Rc::new(move |group, id, action| {
                    if let Some(ui) = ui.upgrade() {
                        if let Some(pane) = ui.terminal.borrow().playback_pane(group, id) {
                            action.apply(pane);
                            ui.area.queue_render();
                        }
                        ui.sync_playback_controls();
                        ui.ensure_playback_tick();
                    }
                })
            },
            rename_stack: {
                let ui = self.this.clone();
                Rc::new(move |group, id, name: String| {
                    if let Some(ui) = ui.upgrade() {
                        ui.update_stack(group, id, Some(name), None);
                    }
                })
            },
            color_stack: {
                let ui = self.this.clone();
                Rc::new(move |group, id, color: String| {
                    if let Some(ui) = ui.upgrade() {
                        ui.update_stack(group, id, None, Some(color));
                    }
                })
            },
            ungroup_stack: {
                let ui = self.this.clone();
                Rc::new(move |group, id| {
                    if let Some(ui) = ui.upgrade() {
                        {
                            let mut t = ui.terminal.borrow_mut();
                            if t.stack_in_group(group, id) {
                                t.tab_stacks.dissolve(id);
                            }
                            fit_grid(&mut t);
                        }
                        ui.refresh();
                    }
                })
            },
            detach: {
                let ui = self.this.clone();
                Rc::new(move |group, index| {
                    if let Some(ui) = ui.upgrade() {
                        {
                            let mut t = ui.terminal.borrow_mut();
                            if let Some(id) = t
                                .tabs_ref(group)
                                .and_then(|tabs| tabs.get(index))
                                .map(|tab| tab.id)
                            {
                                t.tab_stacks.detach(id);
                            }
                            fit_grid(&mut t);
                        }
                        ui.refresh();
                    }
                })
            },
            double_click_empty_new_tab: self
                .terminal
                .borrow()
                .settings
                .double_click_empty_tab_bar_new_tab,
            middle_click_tab_close: self.terminal.borrow().settings.middle_click_tab_close,
            select: {
                let ui = self.this.clone();
                Rc::new(move |group, index| {
                    if let Some(ui) = ui.upgrade() {
                        ui.select_tab(group, index);
                    }
                })
            },
            close: {
                let ui = self.this.clone();
                Rc::new(move |group, index| {
                    if let Some(ui) = ui.upgrade() {
                        ui.close_tab(group, index);
                    }
                })
            },
            toggle_zoom: {
                let ui = self.this.clone();
                Rc::new(move |group, index| {
                    if let Some(ui) = ui.upgrade() {
                        ui.toggle_zoom_at(group, index);
                    }
                })
            },
            rename: {
                let ui = self.this.clone();
                Rc::new(move |group, index, name: String| {
                    if let Some(ui) = ui.upgrade() {
                        ui.rename_tab(group, index, &name);
                    }
                })
            },
            drop: {
                let ui = self.this.clone();
                // Rows stay mounted during a drag. A child can exit and change their indices meanwhile.
                let (workspace, snapshot, stacks) = {
                    let t = self.terminal.borrow();
                    (
                        t.current_id(),
                        t.groups
                            .iter()
                            .filter_map(|group| {
                                t.tabs_ref(group.id).map(|tabs| {
                                    (group.id, tabs.iter().map(|tab| tab.id).collect::<Vec<_>>())
                                })
                            })
                            .collect::<HashMap<_, _>>(),
                        t.tab_stacks.stacks.clone(),
                    )
                };
                Rc::new(move |group, index, drop| {
                    if let Some(ui) = ui.upgrade() {
                        let unchanged = {
                            let t = ui.terminal.borrow();
                            t.current_id() == workspace
                                && t.tab_stacks.stacks == stacks
                                && t.groups.len() == snapshot.len()
                                && snapshot.iter().all(|(group, ids)| {
                                    t.tabs_ref(*group).is_some_and(|tabs| {
                                        tabs.iter().map(|tab| tab.id).eq(ids.iter().copied())
                                    })
                                })
                        };
                        if !unchanged {
                            ui.terminal.borrow_mut().group_hint = None;
                            ui.refresh();
                            return;
                        }
                        ui.tab_dropped(group, index, drop);
                    }
                })
            },
            drag_over: {
                let ui = self.this.clone();
                Rc::new(move |group, index, x, y| {
                    if let Some(ui) = ui.upgrade() {
                        ui.drag_hint(group, index, x, y);
                    }
                })
            },
            focus: {
                let ui = self.this.clone();
                Rc::new(move |group| {
                    if let Some(ui) = ui.upgrade() {
                        ui.focus_quiet(group);
                    }
                })
            },
            new_tab: {
                let ui = self.this.clone();
                Rc::new(move |group, stack| {
                    if let Some(ui) = ui.upgrade() {
                        ui.new_tab_in(group, stack);
                    }
                })
            },
            refresh: {
                let ui = self.this.clone();
                Rc::new(move || {
                    if let Some(ui) = ui.upgrade() {
                        ui.refresh();
                    }
                })
            },
        };
        // Focus moves to the terminal before the rows are rebuilt. Rebuilding removes the focused
        // button and GTK keeps a pointer to it, which later hangs the main loop. Interactive text
        // fields and modal windows keep their focus.
        self.restore_terminal_focus_if_allowed();
        let (sessions, names, current) = {
            let t = self.terminal.borrow();
            (
                t.workspaces.iter().map(|ws| ws.id).collect::<Vec<_>>(),
                t.workspaces
                    .iter()
                    .map(|ws| t.session_names.get(&ws.id).cloned())
                    .collect::<Vec<_>>(),
                t.current_id(),
            )
        };
        let select_session = {
            let ui = self.this.clone();
            Rc::new(move |id: usize| {
                if let Some(ui) = ui.upgrade() {
                    ui.select_session(id);
                }
            }) as Rc<dyn Fn(usize)>
        };
        let new_session = {
            let ui = self.this.clone();
            Rc::new(move || {
                if let Some(ui) = ui.upgrade() {
                    ui.new_session();
                }
            }) as Rc<dyn Fn()>
        };
        let rename_session = {
            let ui = self.this.clone();
            Rc::new(move |id: usize, name: String| {
                if let Some(ui) = ui.upgrade() {
                    ui.rename_session(id, &name);
                }
            }) as Rc<dyn Fn(usize, String)>
        };
        let refresh_sessions = {
            let ui = self.this.clone();
            Rc::new(move || {
                if let Some(ui) = ui.upgrade() {
                    ui.refresh();
                }
            }) as Rc<dyn Fn()>
        };
        let close_session = {
            let ui = self.this.clone();
            Rc::new(move |id: usize| {
                if let Some(ui) = ui.upgrade() {
                    ui.close_session(id);
                }
            }) as Rc<dyn Fn(usize)>
        };
        self.chrome.set_sessions(
            &sessions,
            &names,
            current,
            chrome::SessionActions {
                select: select_session,
                new: new_session,
                rename: rename_session,
                refresh: refresh_sessions,
                close: close_session,
            },
        );
        self.chrome.set_rows(placements, actions);
        self.sync_playback_controls();
        self.ensure_playback_tick();
        self.sync_cursor_blink(false);
        self.refresh_restored_tabs();
        self.ai.focused_changed();
        self.area.queue_render();
    }

    /// Moves to the next or previous tab, wrapping around.
    fn step(&self, delta: isize) {
        let next = {
            let t = self.terminal.borrow();
            let len = t.tabs.len() as isize;
            (t.active as isize + delta).rem_euclid(len) as usize
        };
        let focus = self.terminal.borrow().focus;
        self.select_tab(focus, next);
    }

    /// Opens a new shell in a tab after the existing ones and shows it.
    fn new_tab(&self) {
        self.new_tab_with(None, NewTab::default());
    }

    /// Opens recorded VT output as a read-only tab rendered by the regular terminal emulator.
    pub(crate) fn open_recording(
        &self,
        title: String,
        cast: recordings::ParsedCast,
    ) -> Result<(), String> {
        {
            let mut t = self.terminal.borrow_mut();
            if t.tabs.len() >= MAX_TABS {
                return Err(if i18n::is_russian() {
                    format!("можно открыть не более {MAX_TABS} вкладок")
                } else {
                    format!("at most {MAX_TABS} tabs can be open")
                });
            }
            let mut options = t.session_options.clone();
            options.size = Some(cast.size);
            let mut events = Vec::with_capacity(cast.events.len());
            for event in &cast.events {
                let action = match event.kind.as_str() {
                    "o" => korterm_core::ReplayAction::Output(event.data.as_bytes().to_vec()),
                    "r" => {
                        let (columns, lines) = event.data.split_once('x').ok_or(i18n::text(
                            "Invalid resize",
                            "Некорректное изменение размера",
                        ))?;
                        korterm_core::ReplayAction::Resize(TermSize::new(
                            columns.parse().map_err(|_| {
                                i18n::text("Invalid resize columns", "Некорректное число столбцов")
                            })?,
                            lines.parse().map_err(|_| {
                                i18n::text("Invalid resize lines", "Некорректное число строк")
                            })?,
                        ))
                    }
                    _ => continue,
                };
                events.push(korterm_core::ReplayEvent {
                    at: Duration::try_from_secs_f64(event.time).map_err(|_| {
                        i18n::text("Invalid event time", "Некорректное время события")
                    })?,
                    action,
                });
            }
            let session = Session::replay_events(options, events).map_err(|err| {
                format!(
                    "{}: {err}",
                    i18n::text(
                        "could not start the recording player",
                        "не удалось запустить проигрыватель записи"
                    )
                )
            })?;
            let id = t.next_tab_id;
            t.next_tab_id = t.next_tab_id.saturating_add(1);
            let mut tab = Tab::new(id, session, t.default_points);
            tab.custom_title = Some(title);
            tab.playback = true;
            t.tabs.push(tab);
            t.active = t.tabs.len() - 1;
            fit_grid(&mut t);
        }
        self.refresh();
        self.window.present();
        Ok(())
    }

    /// Types the saved password of an ssh tab when ssh asks for it: once, and only if the tab
    /// still holds one, ssh is in the foreground of the pane it was opened with, and the line at
    /// the cursor is a prompt for a password. A password that was never asked for goes stale and
    /// is dropped. The prompt for a host key (`yes/no`) is not a password prompt, and is left to
    /// the user; so is a second prompt after a wrong password.
    fn offer_saved_password(&self, ws: usize, group: usize, tab: usize, pane: usize) {
        let mut t = self.terminal.borrow_mut();
        let Some(tab) = t
            .tabs_of_ws_mut(ws, group)
            .and_then(|tabs| tabs.get_mut(tab))
        else {
            return;
        };
        if tab.playback {
            return;
        }
        let Some(pending) = tab.password.as_ref() else {
            return;
        };
        if pending.expired(Instant::now()) {
            tab.password = None;
            return;
        }
        // The text must be a prompt for this host's password, and the terminal must be set the way
        // ssh sets it for one (echo off, a line at a time): text that only looks like a prompt,
        // printed by the remote side into an interactive session, is not answered.
        let ready = tab.pane(pane).is_some_and(|session| {
            pending.fits(pane, &session.cursor_line_text())
                && session.echo_off_line_input()
                && session.ssh_destination().is_some()
        });
        if !ready {
            return;
        }
        if let (Some(pending), Some(session)) = (tab.password.take(), tab.pane(pane)) {
            session.write(pending.keystrokes().to_vec());
        }
    }

    /// Lazily reads and types a key passphrase for one exact OpenSSH prompt. The descriptor is
    /// consumed before the asynchronous keyring lookup, so a wrong passphrase is never retried.
    fn offer_identity_passphrase(&self, ws: usize, group: usize, tab_index: usize, pane: usize) {
        let pending = {
            let mut terminal = self.terminal.borrow_mut();
            if terminal.current_id() != ws
                || terminal.focus != group
                || terminal.active != tab_index
            {
                return;
            }
            let Some(tab) = terminal.tabs.get_mut(tab_index) else {
                return;
            };
            if tab.playback {
                return;
            }
            let Some(candidate) = tab.identity_passphrase.as_ref() else {
                return;
            };
            if candidate.expired(Instant::now()) {
                tab.identity_passphrase = None;
                return;
            }
            let ready = tab.active_pane == pane
                && tab.ssh_pinned
                && tab.pane(pane).is_some_and(|session| {
                    candidate.fits(pane, &session.cursor_line_text())
                        && session.echo_off_line_input()
                        && session.ssh_destination().is_some()
                });
            if !ready {
                return;
            }
            let id = tab.id;
            let session = tab.pane(pane).expect("ready pane exists");
            let session_identity = session.identity();
            let output_generation = session.output_generation();
            let input_generation = session.input_generation();
            (
                id,
                session_identity,
                output_generation,
                input_generation,
                tab.identity_passphrase.take().expect("checked above"),
            )
        };

        let ui = self.clone();
        glib::spawn_future_local(async move {
            let (tab_id, session_identity, output_generation, input_generation, pending) = pending;
            let secret =
                match keyring::lookup_identity_passphrase(pending.host(), pending.identity_file())
                    .await
                {
                    Ok(Some(secret)) => secret,
                    Ok(None) => return,
                    Err(err) => {
                        eprintln!(
                            "korterm: cannot read the SSH key passphrase of {}: {err}",
                            pending.host()
                        );
                        return;
                    }
                };
            if pending.expired(Instant::now()) {
                return;
            }
            let mut terminal = ui.terminal.borrow_mut();
            let active = terminal.active;
            let Some(tab) = terminal.tabs.get_mut(active) else {
                return;
            };
            if tab.playback || tab.id != tab_id || tab.active_pane != pane || !tab.ssh_pinned {
                return;
            }
            let Some(session) = tab.pane(pane) else {
                return;
            };
            if session.identity() != session_identity
                || session.output_generation() != output_generation
                || session.input_generation() != input_generation
                || !pending.fits(pane, &session.cursor_line_text())
                || !session.echo_off_line_input()
                || session.ssh_destination().is_none()
            {
                return;
            }
            let mut bytes = zeroize::Zeroizing::new(secret.as_bytes().to_vec());
            bytes.push(b'\r');
            session.write_if_unchanged(
                std::mem::take(&mut *bytes),
                output_generation,
                input_generation,
            );
        });
    }

    /// Opens a tab that connects to `host`.
    ///
    /// The tab is not given a name of its own: it shows `user@host` while ssh connects, and what
    /// the remote shell calls itself afterwards, as any ssh tab does. `accent` is the colour of
    /// the stripe that marks it as an ssh tab.
    fn open_host(
        &self,
        host: &korterm_ssh::Host,
        command: (String, Vec<String>),
        accent: String,
        password: Option<zeroize::Zeroizing<String>>,
        identity_passphrase: Option<korterm_ssh::meta::IdentityPassphrase>,
        resolved: Option<korterm_ssh::Resolved>,
    ) {
        // What ssh will really use, when it was asked; else what the host's entry says.
        let user = resolved
            .as_ref()
            .and_then(|r| r.user.clone())
            .or_else(|| host.user.clone())
            .unwrap_or_else(tab_title::local_user);
        let address = resolved
            .as_ref()
            .and_then(|r| r.host.clone())
            .unwrap_or_else(|| host.host.clone());
        let through_proxy = match &resolved {
            Some(r) => r.through_proxy,
            None => host.jump.is_some(),
        };
        self.new_tab_with(
            Some(command),
            NewTab {
                ssh_group: host.group.clone(),
                ssh_host: Some(host.clone()),
                ssh_alias: Some(host.name.clone()),
                accent: Some(accent),
                ssh: Some(format!("{user}@{address}")),
                // The tab starts with one pane, number 0: the password is for that one, and for
                // the prompt of this account on this host.
                password: password.map(|secret| {
                    passwords::PendingPassword::new(secret, 0, &user, &address, through_proxy)
                }),
                identity_passphrase: identity_passphrase.map(|binding| {
                    passwords::PendingIdentityPassphrase::new(&host.name, binding.identity_file, 0)
                }),
                ..NewTab::default()
            },
        );
        self.area.grab_focus();
    }

    /// Like `new_tab`, but runs `command` instead of the default profile's shell, and gives the
    /// tab what `extra` holds.
    fn new_tab_with(&self, command: Option<(String, Vec<String>)>, extra: NewTab) {
        {
            let mut t = self.terminal.borrow_mut();
            if t.tabs.len() >= MAX_TABS {
                eprintln!("korterm: at most {MAX_TABS} tabs");
                return;
            }
            let ids: Vec<_> = t.tabs.iter().map(|tab| tab.id).collect();
            let Some(inherited_stack) = extra.target.resolve(&t.tab_stacks, &ids, t.active) else {
                return;
            };
            let inherited_stack = if extra.ssh_alias.is_none() {
                inherited_stack
            } else {
                None
            };
            let mut rect = t.focus_panes();
            if !t.tab_rows_visible() && t.tabs.len() == 1 {
                let row = tab_row_space(t.scale, true);
                rect.y += row;
                rect.h = (rect.h - row).max(0.0);
            }
            let points = t.default_points;
            let mut options = spawn_options_for_rect(&mut t, rect, points);
            if command.is_some() {
                options.shell = command;
            }
            match Session::spawn(options) {
                Ok(session) => {
                    let points = t.default_points;
                    let id = t.next_tab_id;
                    t.next_tab_id = t.next_tab_id.saturating_add(1);
                    let mut tab = Tab::new(id, session, points);
                    tab.custom_title = extra.title;
                    tab.accent = extra.accent;
                    tab.ssh_pinned = extra.ssh.is_some();
                    tab.ssh = extra.ssh;
                    tab.ssh_group = extra.ssh_group;
                    tab.ssh_alias = extra.ssh_alias;
                    tab.ssh_host = extra.ssh_host;
                    tab.password = extra.password;
                    tab.identity_passphrase = extra.identity_passphrase;
                    t.tabs.push(tab);
                    t.active = t.tabs.len() - 1;
                    if let Some(stack) = inherited_stack {
                        t.tab_stacks.add(stack, id);
                    } else if t.settings.ssh_auto_group {
                        t.autogroup_ssh(id);
                    }
                    fit_grid(&mut t);
                }
                Err(err) => {
                    eprintln!("korterm: cannot open a tab: {err}");
                    return;
                }
            }
        }
        self.refresh();
    }

    /// The focused group, tab and pane, when that pane's program ended and it is kept open.
    fn active_ended_pane(&self) -> Option<(usize, usize, usize)> {
        let t = self.terminal.borrow();
        let tab = t.tabs.get(t.active)?;
        tab.panes
            .iter()
            .any(|p| p.id == tab.active_pane && p.exited.is_some())
            .then_some((t.focus, t.active, tab.active_pane))
    }

    /// Closes the ended pane only, not the whole tab: a split tab may have a live pane beside it.
    fn close_active_ended_pane(&self) {
        if let Some((group, tab, pane)) = self.active_ended_pane() {
            if !self.remove_pane(group, tab, pane) {
                self.close_without_prompt();
                return;
            }
            self.refresh();
        }
    }

    fn reconnect_active_ended_pane(&self) {
        if let Some((group, tab, pane)) = self.active_ended_pane() {
            self.reconnect_exited_pane(group, tab, pane);
        }
    }

    /// Fills the bar over the terminal. Its buttons never take keyboard focus from the terminal.
    fn build_ended_bar(&self) {
        chrome_theme::register(
            ".ended-bar { background-color: #3b4252; border: 1px solid #4c566a; \
             border-radius: 10px; padding: 6px 10px; } \
             .ended-bar label, .ended-bar label:backdrop { color: #eceff4; } \
             .ended-bar button, .ended-bar button:backdrop { background-image: none; \
             border-image: none; box-shadow: none; background-color: #434c5e; color: #eceff4; \
             border: 1px solid #4c566a; border-radius: 7px; min-height: 28px; min-width: 26px; \
             padding: 4px 12px; } \
             .ended-bar button:hover { background-color: #4c566a; border-color: #88c0d0; } \
             .ended-bar button:active { background-color: #2e3440; border-color: #88c0d0; } \
             .ended-bar button label, .ended-bar button label:backdrop { color: #eceff4; }",
        );
        let text = gtk4::Label::new(Some(i18n::text("Connection ended", "Соединение завершено")));
        self.ended_bar.append(&text);
        for (label, reconnect) in [
            (i18n::text("Reconnect", "Подключиться снова"), true),
            (i18n::text("Close tab", "Закрыть вкладку"), false),
        ] {
            let button = gtk4::Button::with_label(label);
            button.set_focusable(false);
            button.set_focus_on_click(false);
            let weak = self.this.clone();
            button.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    if reconnect {
                        ui.reconnect_active_ended_pane();
                    } else {
                        ui.close_active_ended_pane();
                    }
                    if !ui.quitting.get() {
                        ui.area.grab_focus();
                    }
                }
            });
            self.ended_bar.append(&button);
        }
    }

    /// Shows the bar while the focused pane has ended.
    fn sync_ended_bar(&self) {
        let show = self.active_ended_pane().is_some();
        if self.ended_bar.is_visible() != show {
            self.ended_bar.set_visible(show);
        }
    }

    fn sync_playback_controls(&self) {
        self.chrome.sync_playback_controls(|group, id| {
            self.terminal
                .borrow()
                .playback_pane(group, id)?
                .session
                .replay_status()
        });
    }

    fn control_active_playback(&self, action: PlaybackKey) {
        action.apply(self.terminal.borrow().focused_pane());
        self.area.queue_render();
        self.sync_playback_controls();
        self.ensure_playback_tick();
    }

    /// Does what a shortcut asks for.
    fn perform(&self, action: shortcut::Action) {
        use shortcut::Action;
        match action {
            Action::NewTab => self.new_tab(),
            Action::CloseTab => {
                let (group, active) = {
                    let t = self.terminal.borrow();
                    (t.focus, t.active)
                };
                self.close_tab(group, active);
            }
            Action::NextTab => self.step(1),
            Action::PreviousTab => self.step(-1),
            Action::FocusTab1 => self.focus_tab_index(0),
            Action::FocusTab2 => self.focus_tab_index(1),
            Action::FocusTab3 => self.focus_tab_index(2),
            Action::FocusTab4 => self.focus_tab_index(3),
            Action::FocusTab5 => self.focus_tab_index(4),
            Action::FocusTab6 => self.focus_tab_index(5),
            Action::FocusTab7 => self.focus_tab_index(6),
            Action::FocusTab8 => self.focus_tab_index(7),
            Action::FocusTab9 => self.focus_tab_index(8),
            Action::FocusSession1 => self.focus_session_index(0),
            Action::FocusSession2 => self.focus_session_index(1),
            Action::FocusSession3 => self.focus_session_index(2),
            Action::FocusSession4 => self.focus_session_index(3),
            Action::FocusSession5 => self.focus_session_index(4),
            Action::FocusSession6 => self.focus_session_index(5),
            Action::FocusSession7 => self.focus_session_index(6),
            Action::FocusSession8 => self.focus_session_index(7),
            Action::FocusSession9 => self.focus_session_index(8),
            Action::NextSession => self.step_session(1),
            Action::PreviousSession => self.step_session(-1),
            Action::SplitSide => self.split(true),
            Action::SplitStack => self.split(false),
            Action::ClosePane => self.close_pane(),
            Action::FocusPaneUp => self.focus_pane_side(layout::Side::Top),
            Action::FocusPaneDown => self.focus_pane_side(layout::Side::Bottom),
            Action::FocusPaneLeft => self.focus_pane_side(layout::Side::Left),
            Action::FocusPaneRight => self.focus_pane_side(layout::Side::Right),
            Action::FocusGroupUp => self.focus_group_side(layout::Side::Top),
            Action::FocusGroupDown => self.focus_group_side(layout::Side::Bottom),
            Action::FocusGroupLeft => self.focus_group_side(layout::Side::Left),
            Action::FocusGroupRight => self.focus_group_side(layout::Side::Right),
            Action::NextSplit => self.step_split(1),
            Action::PreviousSplit => self.step_split(-1),
            Action::ToggleZoom => self.toggle_zoom(),
            Action::Copy => copy_selection_from_key(&self.area, &self.terminal.borrow()),
            Action::Paste => paste(&self.area, Rc::clone(&self.terminal)),
            Action::ZoomIn | Action::ZoomOut | Action::ZoomReset => {
                let mut t = self.terminal.borrow_mut();
                let points = match action {
                    Action::ZoomIn => focused_points(&t) + ZOOM_STEP_POINTS,
                    Action::ZoomOut => focused_points(&t) - ZOOM_STEP_POINTS,
                    _ => t.default_points,
                };
                set_font_points(&self.area, &mut t, points);
            }
            Action::ScrollPageUp | Action::ScrollPageDown => {
                let forward = matches!(action, Action::ScrollPageUp);
                {
                    let mut t = self.terminal.borrow_mut();
                    let selection_target = pointer::resolve_active_selection_target(&mut t);
                    let target = selection_target.unwrap_or(PasteTarget {
                        group: t.focus,
                        tab: t.active,
                        pane: t.tabs[t.active].active_pane,
                    });
                    let before = pane_scroll_position(&t, target);
                    if let Some(tab) = t
                        .tabs_ref(target.group)
                        .and_then(|tabs| tabs.get(target.tab))
                    {
                        if let Some(pane) = tab.pane_entry(target.pane) {
                            if pane.session.is_replay() {
                                if let Some(area) = t
                                    .group_areas()
                                    .into_iter()
                                    .find(|area| area.id == target.group)
                                    .map(|area| area.panes)
                                {
                                    let (panes, _) = t.effective_pane_layout(
                                        target.group,
                                        target.tab,
                                        tab,
                                        area,
                                    );
                                    if let Some((_, rect)) =
                                        panes.into_iter().find(|(id, _)| *id == pane.id)
                                    {
                                        let replay_step = replay_viewport_for_pane(&t, pane, rect)
                                            .and_then(|rv| {
                                                (rv.overflow > 0).then_some(
                                                    rv.visible_lines.min(i32::MAX as usize) as i32,
                                                )
                                            });
                                        if let Some(step) = replay_step {
                                            scroll_pane(
                                                &t,
                                                target,
                                                if forward { step } else { -step },
                                            );
                                        } else {
                                            pane.session.scroll(if forward {
                                                Scroll::PageUp
                                            } else {
                                                Scroll::PageDown
                                            });
                                        }
                                    }
                                }
                            } else {
                                pane.session.scroll(if forward {
                                    Scroll::PageUp
                                } else {
                                    Scroll::PageDown
                                });
                            }
                        }
                    }
                    let after = pane_scroll_position(&t, target);
                    if before.is_some() && before != after && selection_target == Some(target) {
                        pointer::sync_selection_after_scroll(&mut t, target);
                    }
                }
                self.area.queue_render();
            }
            Action::ClearScrollback => self.clear_scrollback(),
            Action::NewWindow => self.new_window(),
            Action::Find => self.toggle_find(),
            Action::FindNext => self.find_step(true),
            Action::FindPrevious => self.find_step(false),

            Action::ToggleHosts => self.toggle_hosts(),
            Action::ToggleQuickBar => self.toggle_quick_bar(),
            Action::ToggleAiPanel => self.toggle_ai(),
            Action::QuickCommandsList => self.quick.open_list(),
            Action::RecordTab => self.toggle_record_tab(),
            Action::About => self.show_about(),
        }
    }

    /// Whether the action has something to do now: the host list and the quick commands have
    /// not, with their plugin off.
    fn can_perform(&self, action: shortcut::Action) -> bool {
        match action {
            shortcut::Action::ToggleHosts => self.terminal.borrow().settings.ssh_manager,
            shortcut::Action::ToggleQuickBar | shortcut::Action::QuickCommandsList => {
                self.terminal.borrow().settings.quick_commands
            }
            shortcut::Action::RecordTab => self.terminal.borrow().settings.session_recording,
            shortcut::Action::ToggleAiPanel => self.terminal.borrow().settings.ai_assistant,
            shortcut::Action::ClearScrollback => !self.terminal.borrow().session().is_replay(),
            shortcut::Action::NextSession | shortcut::Action::PreviousSession => {
                self.terminal.borrow().workspaces.len() > 1
            }
            shortcut::Action::NextSplit | shortcut::Action::PreviousSplit => {
                let t = self.terminal.borrow();
                t.tabs[t.active].layout.leaves().len() > 1
            }
            _ => true,
        }
    }

    fn clear_scrollback(&self) {
        {
            let t = self.terminal.borrow();
            let session = t.session();
            if session.is_replay() {
                return;
            }
            session.clear_scrollback();
        }
        if self.find_bar.is_open() {
            self.find_query();
        } else {
            self.terminal.borrow_mut().search.clear();
            self.area.queue_render();
        }
    }

    /// Shows or hides the SSH host list, as its header button does; nothing when the SSH hosts
    /// plugin is off. Hiding hands the keyboard back to the terminal.
    fn toggle_hosts(&self) {
        if !self.terminal.borrow().settings.ssh_manager {
            return;
        }
        self.hosts.toggle();
        if !self.hosts.widget.get_visible() {
            self.area.grab_focus();
        }
    }

    /// Shows or hides the AI panel; nothing when its plugin is off.
    fn toggle_ai(&self) {
        if !self.terminal.borrow().settings.ai_assistant {
            return;
        }
        self.ai.toggle();
    }

    /// Makes the AI panel available or not.
    fn show_ai(&self, on: bool) {
        self.ai.set_enabled(on);
        self.chrome.set_ai_button(on);
        if let Some(action) = self
            .window
            .lookup_action("toggle-ai-panel")
            .and_downcast::<gio::SimpleAction>()
        {
            action.set_enabled(on);
        }
    }

    /// Shows or hides the quick commands bar; nothing when its plugin is off. The keyboard stays
    /// with the terminal.
    fn toggle_quick_bar(&self) {
        if !self.terminal.borrow().settings.quick_commands {
            return;
        }
        self.quick.toggle();
        self.restore_terminal_focus_if_allowed();
    }

    /// Makes the quick commands bar available or not, with its menu item.
    fn show_quick_bar(&self, on: bool) {
        self.quick.set_enabled(on);
        self.chrome.set_quick_button(on);
        if let Some(action) = self
            .window
            .lookup_action("toggle-quick-bar")
            .and_downcast::<gio::SimpleAction>()
        {
            action.set_enabled(on);
        }
    }

    /// Sends a quick command to the focused pane, after asking when `command.confirm` is enabled.
    fn send_quick(&self, command: &korterm_quick::Command, how: korterm_quick::Send) {
        let (bound, target_detail) = {
            let t = self.terminal.borrow();
            let Some(bound) = t.bind_paste_target(None) else {
                return;
            };
            let Some(detail) = format_bound_target_detail(&t, bound) else {
                return;
            };
            (bound, detail)
        };
        let run = command.runs_as(how);
        if command.confirm {
            let name = sanitize_target_label(&command.name);
            let title = if run {
                if i18n::is_russian() {
                    format!("Выполнить «{name}»?")
                } else {
                    format!("Run “{name}”?")
                }
            } else if i18n::is_russian() {
                format!("Вставить «{name}»?")
            } else {
                format!("Paste “{name}”?")
            };
            let action_label = if run {
                i18n::text("Run", "Выполнить")
            } else {
                i18n::text("Paste", "Вставить")
            };
            self.ask_command(
                &title,
                Some(&target_detail),
                &command.text,
                action_label,
                true,
                move |ui: &Ui, edited: String| ui.try_write_quick_to_bound(bound, &edited, run),
            );
        } else if let Err(detail) = self.try_write_quick_to_bound(bound, &command.text, run) {
            modal::alert(
                Some(self.window.upcast_ref()),
                i18n::text(
                    "Target terminal changed or closed",
                    "Целевой терминал изменился или закрылся",
                ),
                &detail,
            );
        }
    }

    /// Types `text` into the bound live pane if it is still active and matches `bound`, with Enter
    /// after it when `run`. Returns `Err(reason)` without writing when the target moved or closed.
    fn try_write_quick_to_bound(
        &self,
        bound: BoundPasteTarget,
        text: &str,
        run: bool,
    ) -> Result<(), String> {
        if text.trim_end_matches(['\r', '\n']).is_empty() {
            return Ok(());
        }
        let outcome = {
            let t = self.terminal.borrow();
            match t.resolve_bound_paste(bound) {
                Some(pane) => {
                    let bracketed = pane
                        .session
                        .with_term(|term| term.mode().contains(TermMode::BRACKETED_PASTE));
                    if t.behavior.scroll_on_keystroke {
                        pane.session.scroll(Scroll::Bottom);
                    }
                    pane.session.write(input::quick_bytes(text, bracketed, run));
                    Ok(())
                }
                None => Err(target_mismatch_message(&t, bound.identity)),
            }
        };
        if outcome.is_ok() {
            self.area.queue_render();
            self.area.grab_focus();
        }
        outcome
    }

    /// Schedules a terminal redraw now and once more after pending theme CSS replacement,
    /// dropdown popdown, and preferences rebuild settle on the main loop.
    fn queue_terminal_redraw(&self) {
        self.area.queue_render();
        self.area.queue_draw();
        self.window.queue_draw();
        let area = self.area.downgrade();
        let window = self.window.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(area) = area.upgrade() {
                if area.is_mapped() {
                    area.queue_render();
                }
            }
            if let Some(window) = window.upgrade() {
                if window.is_mapped() {
                    window.queue_draw();
                }
            }
        });
    }

    /// Applies a changed settings value to the running window and remembers it. Returns the
    /// reason when the settings cannot be applied, and then changes nothing.
    fn apply_settings(&self, settings: Settings) -> Result<(), String> {
        settings.validate().map_err(|err| err.to_string())?;
        let themes = self.terminal.borrow().themes.clone();
        let palette = settings
            .resolved_palette(&themes)
            .map_err(|err| err.to_string())?;
        let font = settings.font.clone();
        let command = settings.resolved_command();
        let scrollback = settings.resolved_scrollback();

        let font_changed = {
            let t = self.terminal.borrow();
            font != t.font
        };
        if font_changed {
            // The new font must load before anything changes.
            let scale = self.terminal.borrow().scale;
            load_atlas(&font, font.size, scale).map_err(|err| err.to_string())?;
        }

        // Change the actual tray runtime only after all other fallible preparation succeeded.
        self.tray_manager
            .configure(
                settings.tray_icon,
                settings.tray_icon_style,
                settings.tray_badge_color,
            )
            .map_err(|err| {
                format!(
                    "{}: {err}",
                    i18n::text(
                        "cannot update system tray",
                        "не удалось обновить значок в области уведомлений"
                    )
                )
            })?;

        settings::apply_interface_scale(settings.interface_scale);
        tabler_icons::set_interface_scale(settings.interface_scale);
        // The tabs grow with the interface scale, and so do the buttons of the quick commands bar.
        self.quick.sync_tab_height();

        {
            let mut t = self.terminal.borrow_mut();
            if font_changed {
                // Every pane takes the new default size, and the atlases are made again.
                t.font = font.clone();
                t.atlases.clear();
                if let Some(renderer) = t.renderer.as_mut() {
                    renderer.forget_atlases();
                }
                for tab in &mut t.tabs {
                    for pane in &mut tab.panes {
                        pane.points = font.size;
                    }
                }
                for group in &mut t.groups {
                    for tab in &mut group.tabs {
                        for pane in &mut tab.panes {
                            pane.points = font.size;
                        }
                    }
                }
                for ws in &mut t.workspaces {
                    for tab in &mut ws.tabs {
                        for pane in &mut tab.panes {
                            pane.points = font.size;
                        }
                    }
                    for group in &mut ws.groups {
                        for tab in &mut group.tabs {
                            for pane in &mut tab.panes {
                                pane.points = font.size;
                            }
                        }
                    }
                }
            }
            t.behavior = Behavior::from_settings(&settings);
            t.tab_names = tab_title::Names::new(&settings.tab_title);
            t.bindings = shortcut::Bindings::from_settings(
                &settings.shortcuts,
                settings.pass_function_keys_to_terminal,
            );
            t.palette = palette;
            let colors = term_colors(&t.palette);
            t.default_points = font.size;
            t.session_options.shell = command;
            t.session_options.working_directory = settings.working_directory.clone();
            t.session_options.scrollback_lines = Some(scrollback);
            t.session_options.protect_scrollback = settings.protect_scrollback;
            t.session_options.word_chars = Some(settings.selection_word_chars.clone());
            t.session_options.cursor_shape = cursor_shape_of(settings.cursor_style);
            t.session_options.colors = Some(colors.clone());
            let protect_scrollback = settings.protect_scrollback;
            for tab in &t.tabs {
                for pane in &tab.panes {
                    pane.session.set_protect_scrollback(protect_scrollback);
                    pane.session.set_colors(colors.clone());
                }
            }
            for group in &t.groups {
                for tab in &group.tabs {
                    for pane in &tab.panes {
                        pane.session.set_protect_scrollback(protect_scrollback);
                        pane.session.set_colors(colors.clone());
                    }
                }
            }
            for ws in &t.workspaces {
                for tab in &ws.tabs {
                    for pane in &tab.panes {
                        pane.session.set_protect_scrollback(protect_scrollback);
                        pane.session.set_colors(colors.clone());
                    }
                }
                for group in &ws.groups {
                    for tab in &group.tabs {
                        for pane in &tab.panes {
                            pane.session.set_protect_scrollback(protect_scrollback);
                            pane.session.set_colors(colors.clone());
                        }
                    }
                }
            }
            t.settings = settings;
            fit_grid(&mut t);
        }
        {
            let t = self.terminal.borrow();
            follow_theme(&t.themes, &t.settings);
        }
        self.show_hosts_manager(self.terminal.borrow().settings.ssh_manager);
        self.show_quick_bar(self.terminal.borrow().settings.quick_commands);
        self.show_ai(self.terminal.borrow().settings.ai_assistant);
        self.show_recording(self.terminal.borrow().settings.session_recording);
        self.retry_recording();
        self.refresh();
        self.sync_cursor_blink(true);
        self.queue_terminal_redraw();
        Ok(())
    }

    /// Makes the SSH host list available or not; turning it off also closes the panel.
    fn show_hosts_manager(&self, on: bool) {
        self.chrome.set_hosts_button(on);
        if !on && self.hosts.widget.get_visible() {
            self.hosts.hide();
            self.area.grab_focus();
        }
    }

    /// Makes session recording available or not: its header button. Turning it off ends every
    /// recording, at the next refresh.
    fn show_recording(&self, on: bool) {
        self.chrome.set_record_button(on);
    }

    /// Switches recording of the focused tab and its panes on or off. Nothing while a recorded
    /// session or everything covers the tab, as its menu item is then fixed on.
    fn toggle_record_tab(&self) {
        {
            let mut t = self.terminal.borrow_mut();
            let covered = t.recorded_sessions.contains(&t.current_id())
                || t.settings.record_always
                || record::record_all();
            if !t.settings.session_recording || covered {
                return;
            }
            let active = t.active;
            let tab = &mut t.tabs[active];
            tab.record = !tab.record;
        }
        self.retry_recording();
        self.refresh();
    }

    /// After the user changed what is recorded or how: recordings that failed are tried again,
    /// and their errors are worth showing again.
    fn retry_recording(&self) {
        record::retry_keyring_if_missing();
        record::retry(&mut self.terminal.borrow_mut());
        self.record_error.replace(None);
        self.record_error_pending.replace(None);
    }

    /// Switches recording of the session shown, every tab in it, on or off.
    fn toggle_record_session(&self) {
        {
            let mut t = self.terminal.borrow_mut();
            if !t.settings.session_recording {
                return;
            }
            let id = t.current_id();
            if !t.recorded_sessions.remove(&id) {
                t.recorded_sessions.insert(id);
            }
        }
        self.retry_recording();
        self.refresh();
    }

    /// Switches recording of every pane of every window on or off.
    fn toggle_record_all(&self) {
        if !self.terminal.borrow().settings.session_recording {
            return;
        }
        record::set_record_all(!record::record_all());
        let windows: Vec<Rc<Ui>> = self
            .windows
            .upgrade()
            .map(|windows| windows.borrow().clone())
            .unwrap_or_default();
        for ui in windows {
            ui.retry_recording();
            ui.refresh();
        }
    }

    /// Starts and stops recordings to match what is switched on.
    fn sync_recording(&self) {
        let outcome = record::sync(&mut self.terminal.borrow_mut());
        if outcome.needs_keyring_lookup {
            let weak_windows: Vec<Weak<Ui>> = self
                .all_window_uis()
                .into_iter()
                .map(|ui| Rc::downgrade(&ui))
                .collect();
            record::load_keyring_password(move || {
                let live = live_record_windows();
                if !live.is_empty() {
                    for ui in live {
                        ui.sync_recording();
                    }
                } else {
                    for weak in weak_windows {
                        if let Some(ui) = weak.upgrade() {
                            if !ui.quitting.get() && ui.window.application().is_some() {
                                ui.sync_recording();
                            }
                        }
                    }
                }
            });
        }
        self.show_record_errors(outcome.errors);
        self.show_record_state();
    }

    /// Run often: ends the recordings korec gave up on, and keeps the record button in step
    /// with the focused pane, which can change without a refresh.
    fn poll_recording(&self) {
        let should_scan = self.terminal.borrow().settings.session_recording
            || self.record_error_pending.borrow().is_some();
        if should_scan {
            let errors = record::failures(&mut self.terminal.borrow_mut());
            self.show_record_errors(errors);
        }
        self.show_record_state();
    }

    /// The checks of the record menu, and the mark on its button. A wider switch that is on
    /// covers the narrower ones, which then show as on and cannot be changed.
    fn show_record_state(&self) {
        let (enabled, always, tab, session, recording) = {
            let t = self.terminal.borrow();
            let tab = &t.tabs[t.active];
            (
                t.settings.session_recording,
                t.settings.record_always,
                tab.record,
                t.recorded_sessions.contains(&t.current_id()),
                tab.panes
                    .iter()
                    .any(|pane| pane.id == tab.active_pane && pane.recorder.is_some()),
            )
        };
        let all = enabled && (always || record::record_all());
        let snapshot = RecordUiState {
            enabled,
            always,
            tab,
            session,
            recording,
            all,
        };
        if self.record_ui_state.replace(Some(snapshot)) == Some(snapshot) {
            return;
        }
        let states = [
            ("record-tab", tab || session || all, !session && !all),
            ("record-session", session || all, !all),
            ("record-all", all, !always),
        ];
        for (name, on, changeable) in states {
            if let Some(action) = self
                .window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(enabled && changeable);
                action.set_state(&on.to_variant());
            }
        }
        self.chrome.set_recording(enabled && recording);
    }

    /// Tells the user why recording failed, once for each new reason. A window that is not shown
    /// yet (a start to the tray) keeps it until it is.
    fn show_record_errors(&self, errors: Vec<String>) {
        if let Some(error) = errors.into_iter().next() {
            self.record_error_pending.replace(Some(error));
        }
        if !self.window.is_visible() {
            return;
        }
        let Some(error) = self.record_error_pending.take() else {
            return;
        };
        if self.record_error.borrow().as_deref() == Some(error.as_str()) {
            return;
        }
        self.record_error.replace(Some(error.clone()));
        modal::alert(
            Some(self.window.upcast_ref()),
            i18n::text("Session recording failed", "Не удалось записать сеанс"),
            &error,
        );
    }

    /// Applies settings to every window, so a change in Preferences shows in all of them.
    fn apply_settings_everywhere(&self, settings: Settings) -> Result<(), String> {
        self.apply_settings(settings.clone())?;
        let Some(windows) = self.windows.upgrade() else {
            return Ok(());
        };
        let others: Vec<Rc<Ui>> = windows
            .borrow()
            .iter()
            .filter(|ui| !std::ptr::eq(ui.as_ref(), self))
            .cloned()
            .collect();
        for ui in others {
            if let Err(err) = ui.apply_settings(settings.clone()) {
                eprintln!("korterm: settings not applied to a window: {err}");
            }
        }
        Ok(())
    }

    /// The theme with this name as this window has it. The old name "Nord" finds Kornord Dark.
    pub(crate) fn theme_named(&self, name: &str) -> Option<korterm_render::Theme> {
        korterm_render::Theme::find(&self.terminal.borrow().themes, name).cloned()
    }

    fn all_window_uis(&self) -> Vec<Rc<Ui>> {
        let mut windows: Vec<Rc<Ui>> = self
            .windows
            .upgrade()
            .map(|list| list.borrow().clone())
            .unwrap_or_default();
        if !windows.iter().any(|ui| std::ptr::eq(ui.as_ref(), self)) {
            if let Some(me) = self.this.upgrade() {
                windows.push(me);
            }
        }
        windows
    }

    pub(crate) fn snapshot_themes_everywhere(&self) -> Vec<(usize, Vec<korterm_render::Theme>)> {
        self.all_window_uis()
            .into_iter()
            .map(|ui| {
                (
                    ui.window.as_ptr() as usize,
                    ui.terminal.borrow().themes.clone(),
                )
            })
            .collect()
    }

    pub(crate) fn restore_themes_everywhere(
        &self,
        snapshot: Vec<(usize, Vec<korterm_render::Theme>)>,
    ) {
        let windows = self.all_window_uis();
        for (ptr, themes) in snapshot {
            if let Some(ui) = windows.iter().find(|ui| ui.window.as_ptr() as usize == ptr) {
                ui.terminal.borrow_mut().themes = themes;
            }
        }
    }

    /// Inserts or updates themes in every open window without applying settings yet.
    pub(crate) fn merge_themes_everywhere(&self, extra_themes: &[korterm_render::Theme]) {
        if extra_themes.is_empty() {
            return;
        }
        for ui in self.all_window_uis() {
            let mut t = ui.terminal.borrow_mut();
            for theme in extra_themes {
                match t.themes.iter_mut().find(|slot| slot.name == theme.name) {
                    Some(slot) => *slot = theme.clone(),
                    None => t.themes.push(theme.clone()),
                }
            }
        }
    }

    /// Puts `theme` in place of the theme of the same name, or adds it, in every window, then
    /// applies the settings again so the profiles that use it redraw.
    pub(crate) fn replace_theme_everywhere(
        &self,
        theme: korterm_render::Theme,
    ) -> Result<(), String> {
        let mut windows: Vec<Rc<Ui>> = self
            .windows
            .upgrade()
            .map(|list| list.borrow().clone())
            .unwrap_or_default();
        if !windows.iter().any(|ui| std::ptr::eq(ui.as_ref(), self)) {
            windows.push(
                self.this
                    .upgrade()
                    .ok_or(i18n::text("window is closing", "окно закрывается"))?,
            );
        }
        for ui in &windows {
            let mut t = ui.terminal.borrow_mut();
            match t.themes.iter_mut().find(|slot| slot.name == theme.name) {
                Some(slot) => *slot = theme.clone(),
                None => t.themes.push(theme.clone()),
            }
        }
        let settings = self.terminal.borrow().settings.clone();
        self.apply_settings_everywhere(settings)
    }

    /// Splits the focused pane. The new pane gets the focus.
    fn split(&self, vertical: bool) {
        {
            let mut t = self.terminal.borrow_mut();
            if t.tabs[t.active].playback {
                return;
            }
            let points = t.default_points;
            let area = t
                .group_areas_unzoomed()
                .into_iter()
                .find(|group| group.id == t.focus)
                .map_or_else(|| t.focus_panes(), |group| group.panes);
            let divider = t.behavior.divider_width;
            let rect = {
                let tab = &t.tabs[t.active];
                let mut preview = tab.layout.clone();
                let id = tab.next_pane;
                if preview.split(tab.active_pane, vertical, id) {
                    preview
                        .layout(area, divider)
                        .0
                        .into_iter()
                        .find(|(pane_id, _)| *pane_id == id)
                        .map_or(area, |(_, rect)| rect)
                } else {
                    area
                }
            };
            let options = spawn_options_for_rect(&mut t, rect, points);
            let session = match Session::spawn(options) {
                Ok(session) => session,
                Err(err) => {
                    eprintln!("korterm: cannot split: {err}");
                    return;
                }
            };
            let points = t.default_points;
            let active = t.active;
            let tab = &mut t.tabs[active];
            let id = tab.next_pane;
            let focused = tab.active_pane;
            if !tab.layout.split(focused, vertical, id) {
                return;
            }
            tab.zoomed = false;
            tab.next_pane += 1;
            tab.panes.push(Pane::new(id, session, points));
            tab.active_pane = id;
            fit_grid(&mut t);
        }
        self.refresh();
    }

    /// Swaps the focused pane with its neighbour on `side`. The focus stays with the pane.
    fn swap_pane(&self, side: layout::Side) {
        {
            let mut t = self.terminal.borrow_mut();
            let active = t.active;
            let area = viewport_rect(&t);
            let (panes, _) = t.effective_pane_layout(t.focus, active, &t.tabs[active], area);
            let tab = &mut t.tabs[active];
            let Some(other) = layout::neighbor(&panes, tab.active_pane, side) else {
                return;
            };
            let focused = tab.active_pane;
            tab.layout.swap(focused, other);
            fit_grid(&mut t);
        }
        self.refresh();
    }

    /// Closes the focused pane. Closing the last pane of the tab follows `close_tab`; closing a
    /// split pane with an active SSH session asks first when confirmation is enabled.
    fn close_pane(&self) {
        let (group, tab_idx, tab_id, pane_id, panes_len, has_ssh, confirm) = {
            let t = self.terminal.borrow();
            let group = t.focus;
            let tab_idx = t.active;
            let Some(tab) = t.tabs.get(tab_idx) else {
                return;
            };
            let pane_id = tab.active_pane;
            let panes_len = tab.panes.len();
            let confirm = t.settings.confirm_close;
            let has_ssh = confirm
                && panes_len > 1
                && !tab.playback
                && tab
                    .panes
                    .iter()
                    .find(|p| p.id == pane_id)
                    .is_some_and(Pane::has_active_ssh);
            (group, tab_idx, tab.id, pane_id, panes_len, has_ssh, confirm)
        };
        if panes_len <= 1 {
            self.close_tab(group, tab_idx);
            return;
        }
        if confirm && has_ssh {
            self.ask(
                i18n::text("Close this pane?", "Закрыть эту панель?"),
                i18n::text(
                    "Its active SSH session will be closed.",
                    "Активный SSH-сеанс в ней будет закрыт.",
                ),
                i18n::text("Close", "Закрыть"),
                Rc::new(move |ui: &Ui| ui.close_pane_by_id(tab_id, pane_id)),
            );
            return;
        }
        if !self.remove_pane(group, tab_idx, pane_id) {
            self.window.close();
            return;
        }
        self.refresh();
    }

    fn close_pane_by_id(&self, tab_id: u64, pane_id: usize) {
        let target = self.terminal.borrow().find_tab_by_id(tab_id);
        let Some((group, tab_idx)) = target else {
            return;
        };
        if !self.remove_pane(group, tab_idx, pane_id) {
            self.window.close();
            return;
        }
        self.refresh();
    }

    /// Kills the process of the focused pane and closes the pane, for a shell that hangs. A tab's
    /// only pane is left alone: closing it is closing the tab, which has its own button.
    fn kill_pane(&self) {
        let (group, tab, pane) = {
            let t = self.terminal.borrow();
            let tab = &t.tabs[t.active];
            if tab.panes.len() < 2 {
                return;
            }
            tab.active().kill();
            (t.focus, t.active, tab.active_pane)
        };
        if self.remove_pane(group, tab, pane) {
            self.refresh();
        }
    }

    /// Removes one pane. When it was the tab's last pane, the tab goes too. Returns false when
    /// no tab is left, and the window should close.
    /// Opens a new tab in group `group`, which becomes the focused group.
    fn new_tab_in(&self, group: usize, stack: Option<u64>) {
        let target = tab_stacks::NewTabTarget::from_row(stack);
        {
            let mut t = self.terminal.borrow_mut();
            let Some((tabs, active)) = t.tabs_of(group) else {
                return;
            };
            let ids: Vec<_> = tabs.iter().map(|tab| tab.id).collect();
            if target.resolve(&t.tab_stacks, &ids, active).is_none() {
                return;
            }
            t.focus_group(group);
        }
        self.new_tab_with(
            None,
            NewTab {
                target,
                ..NewTab::default()
            },
        );
    }

    /// Focuses group `group` without rebuilding the rows.
    fn focus_quiet(&self, group: usize) {
        self.terminal.borrow_mut().focus_group(group);
        self.chrome.mark_focus(group);
        self.refresh_window_title();
        self.sync_ended_bar();
        self.ai.focused_changed();
        self.area.queue_render();
    }

    /// Shows which group has the focus, after a press in the terminal area.
    fn refresh_rows(&self) {
        let (focus, has_splits) = {
            let t = self.terminal.borrow();
            (t.focus, t.can_zoom())
        };
        self.chrome.mark_focus(focus);
        self.refresh_window_title();
        self.sync_ended_bar();
        self.ai.focused_changed();
        if has_splits {
            self.request_refresh();
        }
    }

    /// Repositions overlay tab rows to match updated group areas without rebuilding them.
    fn reposition_rows(&self) {
        let bounds = self.terminal.borrow().row_bounds();
        self.chrome.reposition_rows(&bounds);
    }

    /// Focus changes update the title without rebuilding tab widgets during pointer gestures.
    fn refresh_window_title(&self) {
        let title = self.terminal.borrow().window_title();
        if self.window.title().as_deref() != Some(title.as_str()) {
            self.window.set_title(Some(&title));
            self.chrome.set_terminal_title(&title);
        }
    }

    /// Focuses the tab at visual top-row `slot` in the focused group, if one exists and is not
    /// already active.
    fn focus_tab_index(&self, slot: usize) {
        let target = {
            let t = self.terminal.borrow();
            let group = t.focus;
            t.tab_index_at_visual_slot(group, slot)
                .filter(|&index| index != t.active)
                .map(|index| (group, index))
        };
        if let Some((group, index)) = target {
            self.select_tab(group, index);
        }
    }

    /// Focuses group `group` and makes its tab `index` the active one.
    fn select_tab(&self, group: usize, index: usize) {
        {
            let mut t = self.terminal.borrow_mut();
            t.focus_group(group);
            if index < t.tabs_ref(group).map_or(0, Vec::len) {
                t.set_active_of(group, index);
            }
            fit_grid(&mut t);
        }
        self.refresh();
    }

    /// Closes tab `index` of `group`. A tab with several panes or an active SSH session asks
    /// first, when confirmation is enabled. Closing the window's only tab defers to the window's
    /// own close/tray rules.
    fn close_tab(&self, group: usize, index: usize) {
        let (tab_id, panes, has_ssh, confirm, is_only_tab) = {
            let t = self.terminal.borrow();
            let Some(tab) = t.tabs_ref(group).and_then(|tabs| tabs.get(index)) else {
                return;
            };
            let confirm = t.settings.confirm_close;
            let is_only_tab = t.is_only_tab_in_window();
            let has_ssh = confirm && !is_only_tab && tab.has_active_ssh();
            (tab.id, tab.panes.len(), has_ssh, confirm, is_only_tab)
        };
        if is_only_tab {
            self.window.close();
            return;
        }
        if should_confirm_exit(confirm, panes, has_ssh) {
            let detail = if panes > 1 && has_ssh {
                if i18n::is_russian() {
                    let word = i18n::russian_plural(panes, "панель", "панели", "панелей");
                    format!(
                        "В ней {panes} {word}, включая активный SSH-сеанс; их оболочки будут закрыты."
                    )
                } else {
                    format!(
                        "It has {panes} panes, including an active SSH session; their shells will be closed."
                    )
                }
            } else if panes > 1 {
                if i18n::is_russian() {
                    let word = i18n::russian_plural(panes, "панель", "панели", "панелей");
                    format!("В ней {panes} {word}; их оболочки будут закрыты.")
                } else {
                    format!("It has {panes} panes, and their shells will be closed.")
                }
            } else {
                i18n::text(
                    "Its active SSH session will be closed.",
                    "Активный SSH-сеанс в ней будет закрыт.",
                )
                .to_string()
            };
            self.ask(
                i18n::text("Close this tab?", "Закрыть эту вкладку?"),
                &detail,
                i18n::text("Close", "Закрыть"),
                Rc::new(move |ui: &Ui| ui.close_tab_by_id(tab_id)),
            );
            return;
        }
        self.close_tab_now(group, index);
    }

    fn close_tab_by_id(&self, tab_id: u64) {
        let target = self.terminal.borrow().find_tab_by_id(tab_id);
        let Some((group, index)) = target else {
            return;
        };
        self.close_tab_now(group, index);
    }

    fn close_tab_now(&self, group: usize, index: usize) {
        if !self.remove_tab_of(group, index) {
            self.window.close();
            return;
        }
        self.refresh();
    }

    /// Closes session `id` with all its tabs, after asking when it holds more than one tab or an
    /// active SSH session.
    fn close_session(&self, id: usize) {
        let (tabs, has_ssh, confirm, sessions) = {
            let t = self.terminal.borrow();
            let confirm = t.settings.confirm_close;
            let sessions = t.workspaces.len();
            let mut tabs = 0usize;
            let mut has_ssh = false;
            for (ws, _, group_tabs) in t.all_group_tabs() {
                if ws == id {
                    tabs += group_tabs.len();
                    if confirm && sessions >= 2 && !has_ssh {
                        has_ssh = group_tabs.iter().any(Tab::has_active_ssh);
                    }
                }
            }
            (tabs, has_ssh, confirm, sessions)
        };
        // The only session is the window: closing it asks by the window's own rules.
        if sessions < 2 {
            self.window.close();
            return;
        }
        if should_confirm_exit(confirm, tabs, has_ssh) {
            let detail = if tabs > 1 && has_ssh {
                if i18n::is_russian() {
                    let word = i18n::russian_plural(tabs, "вкладка", "вкладки", "вкладок");
                    format!(
                        "В нём {tabs} {word}, включая активный SSH-сеанс; их оболочки будут закрыты."
                    )
                } else {
                    format!(
                        "It has {tabs} tabs, including an active SSH session; their shells will be closed."
                    )
                }
            } else if tabs > 1 {
                if i18n::is_russian() {
                    let word = i18n::russian_plural(tabs, "вкладка", "вкладки", "вкладок");
                    format!("В нём {tabs} {word}; их оболочки будут закрыты.")
                } else {
                    format!("It has {tabs} tabs, and their shells will be closed.")
                }
            } else {
                i18n::text(
                    "Its active SSH session will be closed.",
                    "Активный SSH-сеанс в нём будет закрыт.",
                )
                .to_string()
            };
            self.ask(
                i18n::text("Close this session?", "Закрыть этот сеанс?"),
                &detail,
                i18n::text("Close", "Закрыть"),
                Rc::new(move |ui: &Ui| ui.close_session_now(id)),
            );
            return;
        }
        self.close_session_now(id);
    }

    fn close_session_now(&self, id: usize) {
        {
            let mut t = self.terminal.borrow_mut();
            if t.workspaces.len() < 2 || t.workspace_pos(id).is_none() {
                return;
            }
            t.switch_workspace(id);
            let mut doomed = std::mem::take(&mut t.tabs);
            for group in &mut t.groups {
                doomed.append(&mut group.tabs);
            }
            if t.session_names.remove(&id).is_some() {
                save_session_names(&t.session_names);
            }
            t.drop_current_workspace();
            fit_grid(&mut t);
            // Dropping a session waits for its shell to exit, which must not block the UI.
            std::thread::spawn(move || drop(doomed));
        }
        self.refresh();
    }

    /// Gives session `id` a name; an empty one removes it, so the session shows its number again.
    fn rename_session(&self, id: usize, name: &str) {
        {
            let mut t = self.terminal.borrow_mut();
            let name = name.trim();
            if name.is_empty() {
                t.session_names.remove(&id);
            } else {
                t.session_names.insert(id, truncate_title(name));
            }
            save_session_names(&t.session_names);
        }
        self.refresh();
    }

    /// Gives tab `index` of `group` a name. An empty name goes back to the shell's title.
    fn rename_tab(&self, group: usize, index: usize, name: &str) {
        {
            let mut t = self.terminal.borrow_mut();
            let name = name.trim();
            if let Some(tab) = t.tabs_mut(group).and_then(|tabs| tabs.get_mut(index)) {
                tab.custom_title = (!name.is_empty()).then(|| truncate_title(name));
            }
        }
        self.refresh();
    }

    fn update_stack(&self, group: usize, id: u64, name: Option<String>, color: Option<String>) {
        {
            let mut t = self.terminal.borrow_mut();
            if !t.stack_in_group(group, id) {
                return;
            }
            if let Some(stack) = t.tab_stacks.get_mut(id) {
                if let Some(name) = name {
                    let name = name.trim();
                    if !name.is_empty() {
                        stack.name = truncate_title(name);
                    }
                }
                if let Some(color) = color {
                    if color.len() == 7
                        && color.starts_with('#')
                        && color[1..].bytes().all(|c| c.is_ascii_hexdigit())
                    {
                        stack.color = color;
                    }
                }
            }
        }
        self.refresh();
    }

    /// The group and edge of the terminal area at window position `(x, y)`, if the position is on
    /// an edge of a group. The middle of a group is not an edge.
    fn group_edge_at(&self, x: f64, y: f64) -> Option<(usize, layout::Side)> {
        let point = self
            .window
            .compute_point(&self.area, &gtk4::graphene::Point::new(x as f32, y as f32))?;
        let (w, h) = (f64::from(self.area.width()), f64::from(self.area.height()));
        let (lx, ly) = (f64::from(point.x()), f64::from(point.y()));
        if lx < 0.0 || ly < 0.0 || lx >= w || ly >= h {
            return None;
        }
        let scale = self.terminal.borrow().scale;
        let (px, py) = (point.x() * scale, point.y() * scale);
        let t = self.terminal.borrow();
        let area = t
            .group_areas()
            .into_iter()
            .find(|area| area.area.contains(px, py))?;
        Some((area.id, layout::side_at(area.area, px, py)?))
    }

    /// Shows where a dragged tab would start a new group, while it is over the area.
    fn drag_hint(&self, group: usize, index: usize, x: f64, y: f64) {
        let hint = self.group_edge_at(x, y).filter(|(target, _)| {
            // The only tab of a group would only move onto its own edge: nothing to show.
            let t = self.terminal.borrow();
            *target != group || t.tabs_ref(group).map_or(0, Vec::len) > 1 || index > 0
        });
        let changed = {
            let mut t = self.terminal.borrow_mut();
            let changed = t.group_hint != hint;
            t.group_hint = hint;
            changed
        };
        if changed {
            self.area.queue_render();
        }
    }

    /// Puts a released tab where it was dropped: into a row, or at an edge of the area as a new
    /// group. A drop anywhere else does nothing.
    fn tab_dropped(&self, group: usize, index: usize, drop: chrome::Drop) {
        let edge = match drop {
            chrome::Drop::Window { x, y } => self.group_edge_at(x, y),
            chrome::Drop::Row { .. }
            | chrome::Drop::Stack { .. }
            | chrome::Drop::ReorderStack { .. } => None,
        };
        {
            let mut t = self.terminal.borrow_mut();
            t.group_hint = None;
            match drop {
                chrome::Drop::ReorderStack {
                    group: target,
                    stack,
                    index: boundary,
                } => {
                    t.reorder_stack(group, target, stack, boundary);
                }
                chrome::Drop::Row {
                    group: target,
                    index: position,
                    stack,
                } => {
                    let id = t
                        .tabs_ref(group)
                        .and_then(|tabs| tabs.get(index))
                        .map(|tab| tab.id);
                    if stack.is_none_or(|id| t.stack_in_group(target, id)) {
                        let moved = if target == group {
                            let len = t.tabs_ref(group).map_or(0, Vec::len);
                            if index < len {
                                let at = position
                                    .min(len)
                                    .saturating_sub(usize::from(position > index))
                                    .min(len - 1);
                                t.reorder_tab(group, index, at);
                                t.set_active_of(group, at);
                                true
                            } else {
                                false
                            }
                        } else {
                            t.move_tab(group, index, target, position)
                        };
                        if moved {
                            if let Some(id) = id {
                                if let Some(stack) = stack {
                                    t.tab_stacks.add(stack, id);
                                } else {
                                    t.tab_stacks.detach(id);
                                }
                            }
                        }
                    }
                }
                chrome::Drop::Stack {
                    group: target,
                    index: target_index,
                } => {
                    let source = t
                        .tabs_ref(group)
                        .and_then(|tabs| tabs.get(index))
                        .map(|tab| tab.id);
                    let destination = t
                        .tabs_ref(target)
                        .and_then(|tabs| tabs.get(target_index))
                        .map(|tab| (tab.id, tab.display_title(&t.tab_names)));
                    if let (Some(source), Some((destination, title))) = (source, destination) {
                        if source != destination {
                            let existing = t.tab_stacks.stack_of(destination);
                            let moved = group == target
                                || t.move_tab(group, index, target, target_index + 1);
                            if moved {
                                if let Some(stack) = existing {
                                    t.tab_stacks.add(stack, source);
                                } else {
                                    t.tab_stacks.create(
                                        vec![destination, source],
                                        title,
                                        "#88c0d0".into(),
                                        None,
                                    );
                                }
                                if let Some(at) = t
                                    .tabs_ref(target)
                                    .and_then(|tabs| tabs.iter().position(|tab| tab.id == source))
                                {
                                    t.set_active_of(target, at);
                                }
                                t.focus_group(target);
                            }
                        }
                    }
                }
                chrome::Drop::Window { .. } => {
                    if let Some((target, side)) = edge {
                        t.split_tab(group, index, target, side);
                    }
                }
            }
            fit_grid(&mut t);
        }
        self.area.queue_render();
        self.refresh();
    }

    /// Removes a pane of session `ws`. A background session is shown just for the removal.
    fn remove_pane_of_session(&self, ws: usize, group: usize, tab: usize, pane: usize) -> bool {
        let home = self.terminal.borrow().current_id();
        if ws == home {
            return self.remove_pane(group, tab, pane);
        }
        self.terminal.borrow_mut().switch_workspace(ws);
        let open = self.remove_pane(group, tab, pane);
        self.terminal.borrow_mut().switch_workspace(home);
        open
    }

    /// Shows session `id`, with its own tab groups.
    fn select_session(&self, id: usize) {
        {
            let mut t = self.terminal.borrow_mut();
            t.switch_workspace(id);
            fit_grid(&mut t);
        }
        self.refresh();
    }

    /// Shows the session at `index` in `workspaces`, if one exists and is not already shown.
    fn focus_session_index(&self, index: usize) {
        let id = {
            let t = self.terminal.borrow();
            t.workspaces
                .get(index)
                .map(|ws| ws.id)
                .filter(|&id| id != t.current_id())
        };
        if let Some(id) = id {
            self.select_session(id);
        }
    }

    /// Cycles to the next or previous session (workspace), wrapping around.
    fn step_session(&self, delta: isize) {
        let next_id = {
            let t = self.terminal.borrow();
            if t.workspaces.len() < 2 {
                return;
            }
            let len = t.workspaces.len() as isize;
            let next_idx = (t.current as isize + delta).rem_euclid(len) as usize;
            t.workspaces[next_idx].id
        };
        self.select_session(next_id);
    }

    /// Toggles maximizing the focused pane within its tab, leaving neighboring groups visible.
    fn toggle_zoom(&self) {
        {
            let mut t = self.terminal.borrow_mut();
            t.toggle_zoom_focused();
            fit_grid(&mut t);
        }
        self.refresh();
        self.restore_terminal_focus_if_allowed();
        self.area.queue_render();
    }

    /// Focuses `(group, index)` if needed and toggles zoom mode for it.
    fn toggle_zoom_at(&self, group: usize, index: usize) {
        let changed = {
            let mut t = self.terminal.borrow_mut();
            let changed = t.toggle_zoom_at(group, index);
            if changed {
                fit_grid(&mut t);
            }
            changed
        };
        if changed {
            self.refresh();
            self.restore_terminal_focus_if_allowed();
            self.area.queue_render();
        }
    }

    /// Cycles through the active tab's panes, preserving independent tab-local zoom.
    fn step_split(&self, delta: isize) {
        let (changed, keep_zoom) = self.terminal.borrow_mut().step_split(delta);
        if keep_zoom {
            fit_grid(&mut self.terminal.borrow_mut());
        }
        if changed || keep_zoom {
            self.refresh();
            self.restore_terminal_focus_if_allowed();
            self.area.queue_render();
        }
    }

    /// Moves pane focus to the neighbor on `side` only within the active tab.
    fn focus_pane_side(&self, side: layout::Side) {
        let (changed, keep_zoom) = self.terminal.borrow_mut().focus_pane_side(side);
        if keep_zoom {
            fit_grid(&mut self.terminal.borrow_mut());
        }
        if changed || keep_zoom {
            self.refresh();
            self.restore_terminal_focus_if_allowed();
            self.area.queue_render();
        }
    }

    /// Moves focus directly to the adjacent split tab group on `side`.
    fn focus_group_side(&self, side: layout::Side) {
        let (changed, keep_zoom) = self.terminal.borrow_mut().focus_group_side(side);
        if keep_zoom {
            fit_grid(&mut self.terminal.borrow_mut());
        }
        if changed || keep_zoom {
            self.refresh();
            self.restore_terminal_focus_if_allowed();
            self.area.queue_render();
        }
    }

    /// Starts a session with one tab, shown over the whole window.
    fn new_session(&self) {
        let workspace = {
            let mut t = self.terminal.borrow_mut();
            let row = tab_row_space(t.scale, !t.settings.hide_single_tab_bar);
            let rect = layout::Rect {
                x: 0.0,
                y: row,
                w: t.viewport[0],
                h: (t.viewport[1] - row).max(0.0),
            };
            let points = t.default_points;
            let options = spawn_options_for_rect(&mut t, rect, points);
            let session = match Session::spawn(options) {
                Ok(session) => session,
                Err(err) => {
                    eprintln!("korterm: cannot start a session: {err}");
                    return;
                }
            };
            let tab_id = t.next_tab_id;
            t.next_tab_id = t.next_tab_id.saturating_add(1);
            Workspace {
                id: t.next_workspace_id(),
                tabs: vec![Tab::new(tab_id, session, t.default_points)],
                active: 0,
                groups: vec![TabGroup {
                    id: 0,
                    tabs: Vec::new(),
                    active: 0,
                }],
                focus: 0,
                arrangement: layout::Node::leaf(0),
                next_group: 1,
            }
        };
        let id = workspace.id;
        {
            let mut t = self.terminal.borrow_mut();
            t.add_workspace(workspace);
            t.switch_workspace(id);
            fit_grid(&mut t);
        }
        self.refresh();
    }

    /// Joins every tab group into one.
    fn merge_groups(&self) {
        {
            let mut t = self.terminal.borrow_mut();
            t.merge_groups();
            fit_grid(&mut t);
        }
        self.refresh();
    }

    fn remove_pane(&self, group: usize, tab: usize, pane: usize) -> bool {
        // A stale exit for a pane that is already gone changes nothing.
        let (known, last_pane) = {
            let mut t = self.terminal.borrow_mut();
            match t.tabs_mut(group).and_then(|tabs| tabs.get(tab)) {
                Some(tab_ref) => (
                    tab_ref.panes.iter().any(|p| p.id == pane),
                    tab_ref.panes.len() == 1,
                ),
                None => (false, false),
            }
        };
        if !known {
            return true;
        }
        if last_pane {
            return self.remove_tab_of(group, tab);
        }
        let mut t = self.terminal.borrow_mut();
        let was_focused_pane = t.focus == group
            && t.active == tab
            && t.tabs
                .get(tab)
                .is_some_and(|tab_ref| tab_ref.active_pane == pane);
        let removed = {
            let Some(tab_ref) = t.tabs_mut(group).and_then(|tabs| tabs.get_mut(tab)) else {
                return true;
            };
            let Some(position) = tab_ref.panes.iter().position(|p| p.id == pane) else {
                return true;
            };
            let removed = tab_ref.panes.remove(position);
            tab_ref.layout.remove(pane);
            let was_active_pane = tab_ref.active_pane == pane;
            if was_active_pane {
                tab_ref.active_pane = tab_ref.layout.leaves()[0];
            }
            if was_focused_pane || was_active_pane || tab_ref.panes.len() < 2 {
                tab_ref.zoomed = false;
            }
            removed
        };

        // The panes left behind take the freed space.
        fit_grid(&mut t);
        // Dropping a session waits for its shell to exit, which must not block the UI.
        std::thread::spawn(move || drop(removed));
        true
    }

    /// Drops tab `index` of group `group` and keeps the active index valid. Returns false when
    /// no tab is left, and the window should close.
    fn remove_tab_of(&self, group: usize, index: usize) -> bool {
        let mut t = self.terminal.borrow_mut();
        let Some(tab) = t.take_tab(group, index) else {
            // Nothing could be taken: an index past the end is ignored, the last tab is kept by
            // the window closing, which the caller does on false.
            return t.tabs_ref(group).is_some_and(|tabs| index >= tabs.len());
        };
        fit_grid(&mut t);
        // Dropping a session waits for its shell to exit, which must not block the UI.
        std::thread::spawn(move || drop(tab));
        true
    }
}

/// A tab group: a set of tabs with its own active tab. The focused group's tabs live in
/// `Terminal::tabs` instead, and its entry here keeps only the id.
#[derive(Default)]
struct TabGroup {
    id: usize,
    tabs: Vec<Tab>,
    active: usize,
}

/// The tabs of group `id` and their active index. The focused group's are passed in directly.
fn group_tabs<'a>(
    focus: usize,
    focus_tabs: &'a Vec<Tab>,
    focus_active: usize,
    groups: &'a [TabGroup],
    id: usize,
) -> Option<(&'a Vec<Tab>, usize)> {
    if id == focus {
        return Some((focus_tabs, focus_active));
    }
    let group = groups.iter().find(|group| group.id == id)?;
    Some((&group.tabs, group.active))
}

/// A group's area in device pixels: the whole area, and the part below its tab row where its
/// panes are drawn.
#[derive(Debug, Clone, Copy)]
struct GroupArea {
    id: usize,
    area: layout::Rect,
    panes: layout::Rect,
}

impl Terminal {
    fn window_title(&self) -> String {
        let tab = &self.tabs[self.active];
        let fallback = tab.display_title(&self.tab_names);
        let session = self.session();
        // /proc reports the local SSH process directory, not the remote shell directory.
        if let Some((pid, destination)) = session.ssh_process() {
            return tab
                .panes
                .iter()
                .find(|p| p.id == tab.active_pane)
                .map_or(destination.clone(), |pane| {
                    pane.ssh_window_title(pid, &destination)
                });
        }
        let cwd = session.working_directory();
        self.tab_names.window_title(cwd.as_deref(), &fallback)
    }

    fn group_pos(&self, id: usize) -> Option<usize> {
        self.groups.iter().position(|group| group.id == id)
    }

    fn stack_in_group(&self, group: usize, stack: u64) -> bool {
        self.tabs_ref(group).is_some_and(|tabs| {
            tabs.iter()
                .any(|tab| self.tab_stacks.stack_of(tab.id) == Some(stack))
        })
    }

    fn reorder_stack(&mut self, source: usize, target: usize, stack: u64, boundary: usize) {
        if source != target || !self.stack_in_group(source, stack) {
            return;
        }
        let Some((tabs, active)) = self.tabs_of(source) else {
            return;
        };
        let ids: Vec<_> = tabs.iter().map(|tab| tab.id).collect();
        let Some(active_id) = ids.get(active).copied() else {
            return;
        };
        let Some(stack) = self.tab_stacks.get(stack) else {
            return;
        };
        let Some(order) = tab_stacks::relocation_plan(&ids, &stack.members, boundary) else {
            return;
        };
        let new_active = order
            .iter()
            .position(|index| ids[*index] == active_id)
            .unwrap();
        let tabs = self.tabs_mut(source).unwrap();
        let mut old: Vec<_> = std::mem::take(tabs).into_iter().map(Some).collect();
        *tabs = order
            .into_iter()
            .map(|index| old[index].take().unwrap())
            .collect();
        // Do not activate the representative: retain the previous last_active metadata.
        if source == self.focus {
            self.active = new_active;
        } else if let Some(position) = self.group_pos(source) {
            self.groups[position].active = new_active;
        }
    }

    fn autogroup_ssh(&mut self, id: u64) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        let Some(group) = tab
            .ssh_group
            .clone()
            .filter(|group| !group.trim().is_empty())
        else {
            return;
        };
        let color = tab.accent.clone().unwrap_or_else(|| "#88c0d0".into());
        let existing = self
            .tab_stacks
            .stacks
            .iter()
            .find(|stack| {
                stack.ssh_group.as_ref() == Some(&group)
                    && self.tabs.iter().any(|tab| stack.members.contains(&tab.id))
            })
            .map(|stack| stack.id);
        if let Some(stack) = existing {
            self.tab_stacks.add(stack, id);
        } else {
            let other = self
                .tabs
                .iter()
                .find(|tab| {
                    tab.id != id
                        && tab.ssh_group.as_ref() == Some(&group)
                        && self.tab_stacks.stack_of(tab.id).is_none()
                })
                .map(|tab| tab.id);
            if let Some(other) = other {
                self.tab_stacks
                    .create(vec![other, id], group.clone(), color, Some(group));
                self.tab_stacks.activate(id);
            }
        }
    }

    fn tabs_of(&self, id: usize) -> Option<(&Vec<Tab>, usize)> {
        group_tabs(self.focus, &self.tabs, self.active, &self.groups, id)
    }

    fn tabs_ref(&self, id: usize) -> Option<&Vec<Tab>> {
        self.tabs_of(id).map(|(tabs, _)| tabs)
    }

    fn playback_pane(&self, group: usize, id: u64) -> Option<&Pane> {
        let tab = self
            .tabs_ref(group)?
            .iter()
            .find(|tab| tab.id == id && tab.playback)?;
        let pane = tab.pane_entry(tab.active_pane)?;
        pane.session.is_replay().then_some(pane)
    }

    fn tabs_mut(&mut self, id: usize) -> Option<&mut Vec<Tab>> {
        if id == self.focus {
            return Some(&mut self.tabs);
        }
        let pos = self.group_pos(id)?;
        Some(&mut self.groups[pos].tabs)
    }

    fn set_active_of(&mut self, id: usize, index: usize) {
        if let Some(tab) = self
            .tabs_ref(id)
            .and_then(|tabs| tabs.get(index))
            .map(|tab| tab.id)
        {
            self.tab_stacks.activate(tab);
        }
        if id == self.focus {
            self.active = index;
        } else if let Some(pos) = self.group_pos(id) {
            self.groups[pos].active = index;
        }
    }

    /// Takes the tabs and active index of the group at `pos` out, leaving its id in place.
    fn swap_out_group(&mut self, pos: usize) -> (Vec<Tab>, usize) {
        let group = &mut self.groups[pos];
        (std::mem::take(&mut group.tabs), group.active)
    }

    /// Makes group `id` the focused one: its tabs become the visible ones.
    fn focus_group(&mut self, id: usize) {
        if id == self.focus || self.group_pos(id).is_none() {
            return;
        }
        let old = self.focus;
        if let Some(pos) = self.group_pos(old) {
            self.groups[pos].tabs = std::mem::take(&mut self.tabs);
            self.groups[pos].active = self.active;
        }
        if let Some(pos) = self.group_pos(id) {
            let (tabs, active) = self.swap_out_group(pos);
            self.tabs = tabs;
            self.active = active;
        }
        self.focus = id;
    }

    fn tab_rows_visible(&self) -> bool {
        !self.settings.hide_single_tab_bar
            || !matches!(self.arrangement, layout::Node::Leaf(_))
            || self.tabs.len() != 1
            || self.tabs.iter().any(|tab| tab.playback)
    }

    /// Height reserved above a group's panes for its tab row(s), in device pixels.
    fn group_row_space(&self, group_id: usize) -> f32 {
        if !self.tab_rows_visible() {
            return 0.0;
        }
        let has_lower = self
            .tabs_of(group_id)
            .and_then(|(tabs, active)| tabs.get(active))
            .and_then(|tab| self.tab_stacks.stack_of(tab.id))
            .is_some();
        ((chrome::tab_rows_total_height(self.scale, has_lower) + ROW_GAP) * self.scale).round()
    }

    fn group_row_spaces(&self) -> HashMap<usize, f32> {
        self.arrangement
            .leaves()
            .into_iter()
            .map(|id| (id, self.group_row_space(id)))
            .collect()
    }

    /// Whether the focused tab has multiple layout panes that can be maximized.
    pub(crate) fn can_zoom(&self) -> bool {
        self.tabs
            .get(self.active)
            .is_some_and(|tab| tab.layout.leaves().len() > 1)
    }

    /// Whether zoom mode is currently active (always false if there are no splits).
    pub(crate) fn is_zoomed(&self) -> bool {
        self.is_tab_zoomed(self.focus, self.active)
    }

    fn is_tab_zoomed(&self, group: usize, index: usize) -> bool {
        self.tabs_ref(group)
            .and_then(|tabs| tabs.get(index))
            .is_some_and(|tab| tab.zoomed && tab.layout.leaves().len() > 1)
    }

    fn tab_split(tab: &Tab) -> chrome::TabSplit {
        let leaves = tab.layout.leaves();
        let total = leaves.len();
        if total < 2 {
            return chrome::TabSplit::None;
        }
        let current = leaves
            .iter()
            .position(|&pane| pane == tab.active_pane)
            .unwrap_or(0)
            + 1;
        if tab.zoomed {
            chrome::TabSplit::Zoomed { current, total }
        } else {
            chrome::TabSplit::Split { current, total }
        }
    }

    /// Toggles pane zoom inside the focused tab without altering layout trees.
    fn toggle_zoom_focused(&mut self) {
        self.toggle_zoom_at(self.focus, self.active);
    }

    /// Focuses `(group, index)` and toggles zoom using that tab's displayed zoomed state.
    /// Returns `false` without mutation for an unknown tab or a tab without pane splits.
    fn toggle_zoom_at(&mut self, group: usize, index: usize) -> bool {
        let Some(tab) = self.tabs_ref(group).and_then(|tabs| tabs.get(index)) else {
            return false;
        };
        if tab.layout.leaves().len() < 2 {
            return false;
        }
        let was_zoomed = tab.zoomed;
        if group != self.focus {
            self.focus_group(group);
        }
        if index != self.active {
            self.set_active_of(group, index);
        }
        self.tabs[self.active].zoomed = !was_zoomed;
        true
    }

    /// Layouts a tab's panes, collapsing to the active pane alone when zoomed.
    pub(crate) fn effective_pane_layout(
        &self,
        _group_id: usize,
        _tab_index: usize,
        tab: &Tab,
        area: layout::Rect,
    ) -> (Vec<(usize, layout::Rect)>, Vec<layout::Divider>) {
        if tab.zoomed && tab.layout.leaves().len() > 1 {
            (vec![(tab.active_pane, area)], Vec::new())
        } else {
            tab.layout.layout(area, self.behavior.divider_width)
        }
    }

    /// Pane areas of every group in the real unzoomed arrangement, in device pixels.
    fn group_areas_unzoomed(&self) -> Vec<GroupArea> {
        let full = layout::Rect {
            x: 0.0,
            y: 0.0,
            w: self.viewport[0],
            h: self.viewport[1],
        };
        let (leaves, _) = self.arrangement.layout(full, self.behavior.divider_width);
        leaves
            .into_iter()
            .map(|(id, area)| {
                let row = self.group_row_space(id);
                GroupArea {
                    id,
                    area,
                    panes: layout::Rect {
                        x: area.x,
                        y: area.y + row,
                        w: area.w,
                        h: (area.h - row).max(0.0),
                    },
                }
            })
            .collect()
    }

    /// Pane areas of every group; tab-local zoom never changes group geometry.
    fn group_areas(&self) -> Vec<GroupArea> {
        self.group_areas_unzoomed()
    }

    /// Bounds of every visible tab row overlay, matching `Ui::refresh`.
    fn row_bounds(&self) -> Vec<chrome::RowBounds> {
        let session = self.current_id();
        let scale = self.scale;
        self.group_areas()
            .into_iter()
            .filter(|area| area.panes.y > area.area.y)
            .flat_map(|area| {
                let Some((tabs, active)) = self.tabs_of(area.id) else {
                    return Vec::new();
                };
                let active_stack = tabs
                    .get(active)
                    .and_then(|tab| self.tab_stacks.stack_of(tab.id));
                let mut rows = vec![row_bounds_for_area(
                    session,
                    &area,
                    scale,
                    active_stack,
                    None,
                )];
                if let Some(id) = active_stack {
                    rows.push(row_bounds_for_area(
                        session,
                        &area,
                        scale,
                        active_stack,
                        Some(id),
                    ));
                }
                rows
            })
            .collect()
    }

    /// The pane area of the focused group, where its panes are laid out.
    fn focus_panes(&self) -> layout::Rect {
        self.group_areas()
            .into_iter()
            .find(|group| group.id == self.focus)
            .map_or(
                layout::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: self.viewport[0],
                    h: self.viewport[1],
                },
                |group| group.panes,
            )
    }

    /// The group whose pane area holds the device-pixel point `(x, y)`.
    fn group_at(&self, x: f32, y: f32) -> Option<usize> {
        self.group_areas()
            .into_iter()
            .find(|group| group.panes.contains(x, y))
            .map(|group| group.id)
    }

    /// Whether the device-pixel point `(x, y)` is in the tab rows of a group. The rows are laid
    /// over the terminal area, so motion there still reaches the terminal widget.
    fn tab_row_at(&self, x: f32, y: f32) -> bool {
        in_tab_rows(self.group_areas(), x, y)
    }

    /// Takes tab `index` out of group `id`. A group left without tabs goes too, as long as the
    /// window keeps another group. Returns `None` for the last tab of the window: it closes then.
    fn take_tab(&mut self, id: usize, index: usize) -> Option<Tab> {
        let len = self.tabs_ref(id)?.len();
        if index >= len {
            return None;
        }

        if len == 1 {
            if self.arrangement.leaves().len() == 1 {
                if self.workspaces.len() > 1 {
                    let tab = self.tabs.remove(0);
                    self.drop_current_workspace();
                    return Some(tab);
                }
                return None;
            }
            let tab = self.tabs_mut(id)?.remove(0);
            self.remove_group(id);

            return Some(tab);
        }
        let tab = self.tabs_mut(id)?.remove(index);
        let active = self.tabs_of(id).map_or(0, |(_, active)| active);
        let new_active = if active >= len - 1 {
            len - 2
        } else if index < active {
            active - 1
        } else {
            active
        };
        self.set_active_of(id, new_active);

        Some(tab)
    }

    /// Removes group `id`, which has no tabs left, from the arrangement. If it was the focused
    /// group, another one takes the focus.
    fn remove_group(&mut self, id: usize) {
        let was_focus = id == self.focus;
        self.arrangement.remove(id);
        if let Some(pos) = self.group_pos(id) {
            self.groups.remove(pos);
        }
        if was_focus {
            let next = self.arrangement.leaves()[0];
            self.focus = usize::MAX;
            if let Some(pos) = self.group_pos(next) {
                let (tabs, active) = self.swap_out_group(pos);
                self.tabs = tabs;
                self.active = active;
            }
            self.focus = next;
        }
    }

    /// Moves tab `index` of group `from` into group `to`, at `position` among its tabs.
    fn move_tab(&mut self, from: usize, index: usize, to: usize, position: usize) -> bool {
        if from == to || self.group_pos(to).is_none() {
            return false;
        }
        let Some(tab) = self.take_tab(from, index) else {
            return false;
        };
        self.tab_stacks.detach(tab.id);
        let Some(tabs) = self.tabs_mut(to) else {
            return false;
        };
        let at = position.min(tabs.len());
        tabs.insert(at, tab);
        self.set_active_of(to, at);
        true
    }

    /// Moves tab `from` to position `to` within group `id`, and makes it the active tab.
    fn reorder_tab(&mut self, id: usize, from: usize, to: usize) {
        let Some(tabs) = self.tabs_mut(id) else {
            return;
        };
        if from >= tabs.len() || to >= tabs.len() || from == to {
            return;
        }
        let tab = tabs.remove(from);
        tabs.insert(to, tab);
        self.set_active_of(id, to);
    }

    /// Puts tab `index` of group `from` into a new group beside group `target`, on `side`, and
    /// focuses the new group. The new group is inserted first, so it takes the part of the target
    /// the drop hint showed; then the source group is removed if it has no tabs left.
    fn split_tab(&mut self, from: usize, index: usize, target: usize, side: layout::Side) -> bool {
        if self.group_pos(target).is_none() {
            return false;
        }
        let len = self.tabs_ref(from).map_or(0, Vec::len);
        if index >= len || (from == target && len == 1) {
            return false;
        }
        let Some(tab) = self.detach_tab(from, index) else {
            return false;
        };
        self.tab_stacks.detach(tab.id);
        let id = self.next_group;
        self.next_group += 1;
        self.groups.push(TabGroup {
            id,
            tabs: vec![tab],
            active: 0,
        });
        self.arrangement.graft(target, side, layout::Node::Leaf(id));
        if self.tabs_ref(from).is_some_and(Vec::is_empty) {
            self.remove_group(from);
        }
        self.focus_group(id);
        true
    }

    /// Takes tab `index` out of group `id`, leaving the group in place even when it is empty.
    fn detach_tab(&mut self, id: usize, index: usize) -> Option<Tab> {
        let len = self.tabs_ref(id)?.len();
        if index >= len {
            return None;
        }
        let tab = self.tabs_mut(id)?.remove(index);
        let active = self.tabs_of(id).map_or(0, |(_, active)| active);
        let new_active = if active >= len - 1 {
            len.saturating_sub(2)
        } else if index < active {
            active - 1
        } else {
            active
        };
        self.set_active_of(id, new_active);
        Some(tab)
    }

    /// Joins every group into the focused one.
    fn merge_groups(&mut self) {
        if self.arrangement.leaves().len() < 2 {
            return;
        }
        let focus = self.focus;
        let mut others = Vec::new();
        let mut kept = Vec::new();
        for group in self.groups.drain(..) {
            if group.id == focus {
                kept.push(group);
            } else {
                others.push(group);
            }
        }
        self.groups = kept;
        for group in others {
            self.tabs.extend(group.tabs);
        }
        self.arrangement = layout::Node::leaf(focus);
    }
}

/// A session: one arrangement of tab groups over the whole window, with its own tabs. The
/// current session's state lives in `Terminal`'s fields; the others are kept here.
struct Workspace {
    id: usize,
    tabs: Vec<Tab>,
    active: usize,
    groups: Vec<TabGroup>,
    focus: usize,
    arrangement: layout::Node,
    next_group: usize,
}

impl Workspace {
    /// A slot with only an id, which stands for the current session while it is shown.
    fn slot(id: usize) -> Self {
        Self {
            id,
            tabs: Vec::new(),
            active: 0,
            groups: Vec::new(),
            focus: 0,
            arrangement: layout::Node::leaf(0),
            next_group: 1,
        }
    }
}

impl Terminal {
    fn workspace_pos(&self, id: usize) -> Option<usize> {
        self.workspaces.iter().position(|ws| ws.id == id)
    }

    /// Id of the session shown.
    fn current_id(&self) -> usize {
        self.workspaces[self.current].id
    }

    /// Shows session `id`. The session shown is kept as it is.
    fn switch_workspace(&mut self, id: usize) {
        let Some(pos) = self.workspace_pos(id) else {
            return;
        };
        if pos == self.current {
            return;
        }
        let current_id = self.current_id();
        let stored = Workspace {
            id: current_id,
            tabs: std::mem::take(&mut self.tabs),
            active: self.active,
            groups: std::mem::take(&mut self.groups),
            focus: self.focus,
            arrangement: std::mem::replace(&mut self.arrangement, layout::Node::leaf(0)),
            next_group: self.next_group,
        };
        self.workspaces[self.current] = stored;
        let next = std::mem::replace(&mut self.workspaces[pos], Workspace::slot(id));
        self.tabs = next.tabs;
        self.active = next.active;
        self.groups = next.groups;
        self.focus = next.focus;
        self.arrangement = next.arrangement;
        self.next_group = next.next_group;
        self.current = pos;
    }

    /// Adds a session, made of `workspace`, after the existing ones.
    fn add_workspace(&mut self, workspace: Workspace) {
        self.workspaces.push(workspace);
    }

    /// The id a new session takes: one higher than every session's.
    fn next_workspace_id(&self) -> usize {
        self.workspaces
            .iter()
            .map(|ws| ws.id)
            .max()
            .map_or(0, |id| id + 1)
    }

    /// Ends the session shown, whose last tab has gone, and shows a neighbour.
    fn drop_current_workspace(&mut self) {
        let removed = self.current;
        let gone = self.workspaces.remove(removed);
        // A later session can take the same id; it starts unrecorded.
        self.recorded_sessions.remove(&gone.id);
        if self.session_names.remove(&gone.id).is_some() {
            save_session_names(&self.session_names);
        }
        let next = removed.min(self.workspaces.len() - 1);
        let id = self.workspaces[next].id;
        let target = std::mem::replace(&mut self.workspaces[next], Workspace::slot(id));
        self.tabs = target.tabs;
        self.active = target.active;
        self.groups = target.groups;
        self.focus = target.focus;
        self.arrangement = target.arrangement;
        self.next_group = target.next_group;
        self.current = next;
    }

    /// The tabs of group `group` in session `ws`, shown or not.
    fn tabs_of_ws(&self, ws: usize, group: usize) -> Option<&Vec<Tab>> {
        let pos = self.workspace_pos(ws)?;
        if pos == self.current {
            return self.tabs_ref(group);
        }
        let stored = &self.workspaces[pos];
        group_tabs(
            stored.focus,
            &stored.tabs,
            stored.active,
            &stored.groups,
            group,
        )
        .map(|(tabs, _)| tabs)
    }

    fn tabs_of_ws_mut(&mut self, ws: usize, group: usize) -> Option<&mut Vec<Tab>> {
        let pos = self.workspace_pos(ws)?;
        if pos == self.current {
            return self.tabs_mut(group);
        }
        let stored = &mut self.workspaces[pos];
        if group == stored.focus {
            return Some(&mut stored.tabs);
        }
        stored
            .groups
            .iter_mut()
            .find(|g| g.id == group)
            .map(|g| &mut g.tabs)
    }

    /// The names a person sees for a target: session, tab group, tab and pane. Stable ids are
    /// never shown. Returns `None` when the session, tab or pane no longer exists.
    pub(crate) fn target_label(&self, tab: u64, pane: usize) -> Option<String> {
        let (session, tab_index, tab_ref) =
            self.all_group_tabs()
                .into_iter()
                .find_map(|(session, _, tabs)| {
                    tabs.iter()
                        .position(|candidate| candidate.id == tab)
                        .map(|index| (session, index, &tabs[index]))
                })?;
        tab_ref.pane_entry(pane)?;
        let position = self.workspace_pos(session)?;
        let session_name = self
            .session_names
            .get(&session)
            .map(|name| sanitize_target_label(name))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| (position + 1).to_string());
        let group = self
            .tab_stacks
            .stack_of(tab)
            .and_then(|id| self.tab_stacks.get(id))
            .map(|stack| sanitize_target_label(&stack.name))
            .filter(|name| !name.is_empty());
        // The tab title is program output (OSC), not trusted metadata; only a user-chosen
        // custom title is shown, and it is sanitized before display.
        let tab_title = tab_ref
            .custom_title
            .as_deref()
            .map(sanitize_target_label)
            .filter(|title| !title.is_empty());
        let mut parts = vec![format!(
            "{} {session_name}",
            i18n::text("Session", "Сессия")
        )];
        if let Some(group) = group {
            parts.push(format!("{} {group}", i18n::text("Group", "Группа")));
        }
        let tab_number = tab_index + 1;
        parts.push(match tab_title {
            Some(title) => format!("{} {tab_number}: {title}", i18n::text("Tab", "Вкладка")),
            None => format!("{} {tab_number}", i18n::text("Tab", "Вкладка")),
        });
        parts.push(format!("{} {}", i18n::text("Pane", "Панель"), pane + 1));
        Some(parts.join(" · "))
    }

    /// Locates `tab_id` inside the active workspace, returning `(group_id, tab_index)`.
    fn find_tab_by_id(&self, tab_id: u64) -> Option<(usize, usize)> {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) {
            return Some((self.focus, index));
        }
        for group in self.groups.iter().filter(|g| g.id != self.focus) {
            if let Some(index) = group.tabs.iter().position(|tab| tab.id == tab_id) {
                return Some((group.id, index));
            }
        }
        None
    }

    /// Whether this window holds only one tab in total (matches `take_tab` refusing removal).
    fn is_only_tab_in_window(&self) -> bool {
        self.workspaces.len() == 1 && self.arrangement.leaves().len() == 1 && self.tabs.len() == 1
    }

    /// Every group of every session, with its tabs, for the event loop.
    fn all_group_tabs(&self) -> Vec<(usize, usize, &Vec<Tab>)> {
        let mut out = Vec::new();
        for (pos, ws) in self.workspaces.iter().enumerate() {
            if pos == self.current {
                out.push((ws.id, self.focus, &self.tabs));
                for group in self.groups.iter().filter(|g| g.id != self.focus) {
                    out.push((ws.id, group.id, &group.tabs));
                }
            } else {
                out.push((ws.id, ws.focus, &ws.tabs));
                for group in ws.groups.iter().filter(|g| g.id != ws.focus) {
                    out.push((ws.id, group.id, &group.tabs));
                }
            }
        }
        out
    }
}

/// Resizes the VT grid so it fits the viewport, leaving room for the padding.
/// Key of the glyph atlas for a font size: sizes are kept to a tenth of a point.
fn atlas_key(points: f32) -> u32 {
    (points * 10.0).round() as u32
}

/// Makes sure the glyph atlas for `points` exists, so its cell metrics can be read and it can be
/// drawn. Returns `false` when the font cannot be loaded at that size.
fn ensure_atlas(t: &mut Terminal, points: f32) -> bool {
    let key = atlas_key(points);
    if t.atlases.contains_key(&key) {
        return true;
    }
    match load_atlas(&t.font, points, t.scale) {
        Ok(mut atlas) => {
            atlas.pre_rasterize_common();
            t.atlases.insert(key, atlas);
            true
        }
        Err(err) => {
            eprintln!("korterm: cannot load the font at {points} pt: {err}");
            false
        }
    }
}

/// Cell metrics of the atlas for `points`, if it was made (see `ensure_atlas`).
pub(crate) fn metrics_at(t: &Terminal, points: f32) -> Option<korterm_render::CellMetrics> {
    t.atlases
        .get(&atlas_key(points))
        .map(|atlas| atlas.metrics())
}

/// Font size of pane `id` in the active tab.
pub(crate) fn pane_points(t: &Terminal, id: usize) -> Option<f32> {
    t.tabs[t.active]
        .panes
        .iter()
        .find(|pane| pane.id == id)
        .map(|pane| pane.points)
}

/// Font size of the focused pane, which is what zooming changes.
fn focused_points(t: &Terminal) -> f32 {
    let tab = &t.tabs[t.active];
    tab.panes
        .iter()
        .find(|pane| pane.id == tab.active_pane)
        .map_or(t.default_points, |pane| pane.points)
}

fn tab_row_space(scale: f32, visible: bool) -> f32 {
    if visible {
        ((chrome::tab_rows_total_height(scale, false) + ROW_GAP) * scale).round()
    } else {
        0.0
    }
}

/// The panes the new group will get when a tab is dropped on `side` of a group whose full area
/// is `area`. The new group has one tab row at the top of its half, so the preview starts below
/// that row instead of extending under the tab strip drawn over the terminal area.
fn split_hint_panes(area: layout::Rect, side: layout::Side, row: f32) -> layout::Rect {
    let half = side.half_of(area);
    layout::Rect {
        y: half.y + row,
        h: (half.h - row).max(0.0),
        ..half
    }
}

/// Logical size of an unsplit grid, including any tab row and terminal padding.
fn initial_grid_size(
    grid: settings::WindowGrid,
    metrics: korterm_render::CellMetrics,
    scale: f32,
    padding: f32,
    tab_rows_visible: bool,
) -> (i32, i32) {
    let pad = (padding * scale).round() * 2.0;
    let tab_row = tab_row_space(scale, tab_rows_visible);
    let width = f32::from(grid.columns) * metrics.width + pad;
    let height = f32::from(grid.rows) * metrics.height + pad + tab_row;
    (
        (width / scale).ceil() as i32,
        (height / scale).ceil() as i32,
    )
}

fn cell_pixels(metrics: korterm_render::CellMetrics) -> (u16, u16) {
    (
        metrics.width.round().clamp(1.0, f32::from(u16::MAX)) as u16,
        metrics.height.round().clamp(1.0, f32::from(u16::MAX)) as u16,
    )
}

fn window_csd_titlebar_height(window: &gtk4::ApplicationWindow, width: i32) -> i32 {
    let body = window.child();
    let mut total = 0;
    let mut child = window.first_child();
    while let Some(widget) = child {
        let next = widget.next_sibling();
        if body.as_ref() != Some(&widget) && widget.property::<bool>("visible") {
            let (min, nat, _, _) = widget.measure(gtk4::Orientation::Vertical, width);
            total += nat.max(min);
        }
        child = next;
    }
    total
}

fn create_terminal_renderer(area: &gtk4::GLArea) -> Result<GlRenderer, String> {
    gl_backend::bind_context(area)?;
    GlRenderer::new().map_err(|error| error.to_string())
}

fn init_gl_area(area: &gtk4::GLArea, terminal: &Shared) {
    let renderer = match create_terminal_renderer(area) {
        Ok(renderer) => renderer,
        Err(error) => {
            eprintln!("korterm: cannot reinitialize terminal graphics: {error}");
            return;
        }
    };
    let mut t = terminal.borrow_mut();
    let scale = (area.scale_factor() as f32).max(1.0);
    if scale != t.scale {
        t.scale = scale;
        t.atlases.clear();
    }
    // The default size's atlas is made here, paying the FreeType cost during realization
    // instead of on the first keypress.
    let size = t.font.size;
    ensure_atlas(&mut t, size);
    t.renderer = Some(renderer);
}

fn spawn_options_for_rect(t: &mut Terminal, rect: layout::Rect, points: f32) -> SessionOptions {
    let mut options = t.session_options.clone();
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return options;
    }
    ensure_atlas(t, points);
    let Some(metrics) = metrics_at(t, points) else {
        return options;
    };
    let pad = (t.behavior.padding * t.scale).round() * 2.0;
    let (columns, lines) = grid_size(metrics, rect.w - pad, rect.h - pad);
    options.size = Some(TermSize::new(columns, lines));
    options.cell_size = Some(cell_pixels(metrics));
    options
}

/// Sizes every pane's grid to its rectangle, using the metrics of its own font size.
fn fit_grid(t: &mut Terminal) {
    if t.viewport[0] <= 0.0 || t.viewport[1] <= 0.0 {
        return;
    }
    ensure_tab_atlases(t);
    let t: &Terminal = t;
    let pad = (t.behavior.padding * t.scale).round() * 2.0;
    // The scrollbar floats over the right edge, shown only while the pointer is over the pane,
    // so it takes no column from the grid: the text uses the whole width.
    for group in t.group_areas() {
        let Some((tabs, active)) = t.tabs_of(group.id) else {
            continue;
        };

        for (tab_index, tab) in tabs.iter().enumerate() {
            let (panes, _) = tab.layout.layout(group.panes, t.behavior.divider_width);
            let visible_panes = (tab_index == active).then(|| {
                t.effective_pane_layout(group.id, tab_index, tab, group.panes)
                    .0
            });
            for (id, normal_rect) in panes {
                // Hidden panes keep their split dimensions, even after losing the zoom viewport.
                let rect = visible_panes
                    .as_ref()
                    .and_then(|panes| panes.iter().find(|(pane, _)| *pane == id))
                    .map_or(normal_rect, |(_, rect)| *rect);
                if rect.w <= 0.0 || rect.h <= 0.0 {
                    continue;
                }
                let Some(pane) = tab.panes.iter().find(|pane| pane.id == id) else {
                    continue;
                };
                let Some(metrics) = metrics_at(t, pane.points) else {
                    continue;
                };
                let cell = cell_pixels(metrics);
                let (columns, lines) = grid_size(metrics, rect.w - pad, rect.h - pad);
                if !pane.session.is_replay() {
                    pane.session.resize(TermSize::new(columns, lines), cell);
                }
            }
        }
    }
}

/// The whole drawing area of the window, in device pixels.
/// Always polls the active directory for the window title, and other tabs when their template
/// needs it. None means polling is not due; Some(true) means tab labels also changed.
fn poll_tab_directories(terminal: &RefCell<Terminal>) -> Option<bool> {
    let mut guard = terminal.borrow_mut();
    let t = &mut *guard;
    if t.cwd_polled.elapsed() < CWD_POLL {
        return None;
    }
    t.cwd_polled = Instant::now();
    let uses_cwd = t.tab_names.uses_cwd();
    let active = t.active;
    let mut changed = false;
    let now = Instant::now();
    for (index, tab) in t.tabs.iter_mut().enumerate() {
        // A restored SSH placeholder has no process to poll until Connect is pressed.
        if tab.pending_ssh.is_some() {
            continue;
        }
        // A saved password that was never asked for does not wait forever (nor for the next
        // bit of output, which is when `offer_saved_password` looks).
        if tab.password.as_ref().is_some_and(|p| p.expired(now)) {
            tab.password = None;
        }
        let ssh = tab.pane(tab.active_pane).and_then(Session::ssh_destination);
        if tab.ssh_pinned {
            // Pane 0 of an SSH-panel tab runs ssh directly (never a local shell). Keep the tab
            // pinned while pane 0 exists—including across startup/exit races and while held open
            // after a failed connection for Reconnect—and unpin only once pane 0 is removed
            // (e.g. a clean exit in a split tab whose other panes stay open).
            if tab.pane_entry(0).is_none() {
                tab.ssh_pinned = false;
                tab.ssh = None;
                tab.ssh_host = None;
                tab.password = None;
                tab.identity_passphrase = None;
                changed = true;
            }
        } else {
            if ssh.is_none() {
                changed |= tab.restore_local_title();
            }
            if tab.ssh != ssh {
                tab.ssh = ssh;
                changed = true;
            }
        }
        if !uses_cwd && index != active {
            continue;
        }
        let cwd = tab
            .pane(tab.active_pane)
            .and_then(Session::working_directory);
        if tab.cwd != cwd {
            tab.cwd = cwd;
            changed = true;
        }
    }
    Some(changed)
}

fn viewport_rect(t: &Terminal) -> layout::Rect {
    t.focus_panes()
}

/// The pane under a point in device pixels, with its rectangle.
pub(crate) fn pane_at(t: &Terminal, x: f32, y: f32) -> Option<(usize, layout::Rect)> {
    let tab = &t.tabs[t.active];
    let (panes, _) = t.effective_pane_layout(t.focus, t.active, tab, viewport_rect(t));
    panes.into_iter().find(|(_, rect)| rect.contains(x, y))
}

/// Width of a pane's scrollbar strip and of its thumb, in pixels at 1x scale.
const SCROLLBAR_STRIP: f32 = 12.0;
/// Thumb width when idle, and the track and thumb width when hovered, at 1x scale.
const SCROLLBAR_THIN: f32 = 4.0;
const SCROLLBAR_WIDE: f32 = 8.0;
const SCROLLBAR_MIN_THUMB: f32 = 24.0;

/// A pane's scrollbar in device pixels: the strip along its right edge, the thumb inside it, and
/// the numbers needed to turn a pointer position into a scroll position.
#[derive(Clone, Copy)]
pub(crate) struct Scrollbar {
    pub strip: layout::Rect,
    pub thumb: layout::Rect,
    /// The scroll position: rows of history above the top of the screen.
    pub offset: i32,
    track_top: f32,
    track_h: f32,
    history: i32,
}

impl Scrollbar {
    /// Converts window coordinates to pane-local coordinates for region rendering.
    fn relative_to(mut self, pane: layout::Rect) -> Self {
        self.strip.x -= pane.x;
        self.strip.y -= pane.y;
        self.thumb.x -= pane.x;
        self.thumb.y -= pane.y;
        self.track_top -= pane.y;
        self
    }

    /// The scroll position for a thumb whose top edge is at device pixel `top`.
    pub fn offset_for_top(&self, top: f32) -> i32 {
        let usable = self.track_h - self.thumb.h;
        if usable <= 0.0 || self.history <= 0 {
            return self.offset;
        }
        let fraction = ((top - self.track_top) / usable).clamp(0.0, 1.0);
        ((1.0 - fraction) * self.history as f32).round() as i32
    }
}

/// The scrollbar of pane `id` in the active tab, or `None` when the pane has no scrollback.
pub(crate) fn scrollbar_of(t: &Terminal, id: usize) -> Option<Scrollbar> {
    scrollbar_in(t, t.focus, id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReplayViewport {
    screen_lines: usize,
    visible_lines: usize,
    history: usize,
    display_offset: usize,
    alt_screen: bool,
    auto_skip_top: usize,
    skip_top: usize,
    overflow: usize,
}

#[allow(clippy::too_many_arguments)]
fn compute_replay_viewport(
    screen_lines: usize,
    visible_lines: usize,
    history: usize,
    display_offset: usize,
    alt_screen: bool,
    last_content_row: Option<usize>,
    cursor_row: Option<usize>,
    pinned_top: Option<usize>,
) -> ReplayViewport {
    let visible_lines = visible_lines.max(1);
    let overflow = screen_lines.saturating_sub(visible_lines);
    let auto_skip_top = if overflow == 0 {
        0
    } else if alt_screen {
        cursor_row
            .map_or(0, |row| row.saturating_sub(visible_lines - 1))
            .min(overflow)
    } else {
        let active_row = match (last_content_row, cursor_row) {
            (Some(a), Some(b)) => a.max(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => 0,
        };
        active_row.saturating_sub(visible_lines - 1).min(overflow)
    };
    let skip_top = if overflow == 0 || display_offset > 0 {
        0
    } else {
        pinned_top.map_or(auto_skip_top, |pinned| pinned.min(overflow))
    };
    ReplayViewport {
        screen_lines,
        visible_lines,
        history,
        display_offset,
        alt_screen,
        auto_skip_top,
        skip_top,
        overflow,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaybackKey {
    TogglePause,
    Restart,
}

impl PlaybackKey {
    fn apply(self, pane: &Pane) {
        let Some(status) = pane.session.replay_status() else {
            return;
        };
        match self {
            Self::TogglePause if !status.finished => {
                let _ = pane.session.pause_replay(!status.paused);
            }
            Self::TogglePause => {}
            Self::Restart => {
                pane.replay_view_top.set(None);
                let _ = pane.session.restart_replay();
            }
        }
    }
}

fn playback_key_action(
    keyval: gdk::Key,
    latin: gdk::Key,
    state: gdk::ModifierType,
) -> Option<PlaybackKey> {
    let cmd_mods = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SUPER_MASK
        | gdk::ModifierType::META_MASK;
    if state.intersects(cmd_mods) {
        return None;
    }
    if keyval == gdk::Key::space && !state.intersects(gdk::ModifierType::SHIFT_MASK) {
        return Some(PlaybackKey::TogglePause);
    }
    if latin == gdk::Key::r || latin == gdk::Key::R {
        return Some(PlaybackKey::Restart);
    }
    None
}

fn replay_live_auto_skip_top(session: &Session, visible_lines: usize) -> usize {
    let visible_lines = visible_lines.max(1);
    session.with_term(|term| {
        let lines = term.screen_lines();
        let overflow = lines.saturating_sub(visible_lines);
        if overflow == 0 {
            return 0;
        }
        let alt_screen = term.mode().contains(TermMode::ALT_SCREEN);
        let cursor_row = replay_cursor_row(term.grid().cursor.point.line.0, 0, lines);
        let grid = term.grid();
        let last_content_row = if alt_screen {
            None
        } else {
            let mut last = None;
            let cols = grid.columns();
            for row in 0..lines {
                let grid_line = alacritty_terminal::index::Line(row as i32);
                if (0..cols).any(|col| {
                    let c = grid[grid_line][alacritty_terminal::index::Column(col)].c;
                    c != ' ' && !c.is_control()
                }) {
                    last = Some(row);
                }
            }
            last
        };
        compute_replay_viewport(
            lines,
            visible_lines,
            grid.history_size(),
            0,
            alt_screen,
            last_content_row,
            cursor_row,
            None,
        )
        .auto_skip_top
    })
}

fn replay_viewport_for_pane(
    t: &Terminal,
    pane: &Pane,
    rect: layout::Rect,
) -> Option<ReplayViewport> {
    if !pane.session.is_replay() {
        return None;
    }
    let metrics = metrics_at(t, pane.points)?;
    let pad_both = (t.behavior.padding * t.scale).round() * 2.0;
    let visible_lines = grid_size(metrics, rect.w - pad_both, rect.h - pad_both).1;
    let (screen_lines, history, display_offset, alt_screen, last_content_row, cursor_row) =
        pane.session.with_term(|term| {
            let content = term.renderable_content();
            let lines = term.screen_lines();
            let history = term.grid().history_size();
            let display_offset = content.display_offset;
            let alt_screen = term.mode().contains(TermMode::ALT_SCREEN);
            if lines <= visible_lines || display_offset > 0 {
                return (lines, history, display_offset, alt_screen, None, None);
            }
            let cursor_row =
                replay_cursor_row(term.grid().cursor.point.line.0, display_offset, lines);
            let mut last_content_row = None;
            if !alt_screen {
                for indexed in content.display_iter {
                    let line = indexed.point.line.0 + display_offset as i32;
                    if line >= 0
                        && (line as usize) < lines
                        && indexed.cell.c != ' '
                        && !indexed.cell.c.is_control()
                    {
                        let row = line as usize;
                        last_content_row =
                            Some(last_content_row.map_or(row, |prev: usize| prev.max(row)));
                    }
                }
            }
            (
                lines,
                history,
                display_offset,
                alt_screen,
                last_content_row,
                cursor_row,
            )
        });
    let rv = compute_replay_viewport(
        screen_lines,
        visible_lines,
        history,
        display_offset,
        alt_screen,
        last_content_row,
        cursor_row,
        pane.replay_view_top.get(),
    );
    if rv.overflow == 0 {
        pane.replay_view_top.set(None);
    }
    Some(rv)
}

pub(crate) fn pane_replay_skip_top(
    t: &Terminal,
    group: usize,
    id: usize,
    rect: layout::Rect,
) -> usize {
    let Some((tabs, active)) = t.tabs_of(group) else {
        return 0;
    };
    tabs.get(active)
        .and_then(|tab| tab.pane_entry(id))
        .and_then(|pane| replay_viewport_for_pane(t, pane, rect))
        .map_or(0, |rv| rv.skip_top)
}

pub(crate) fn pane_visible_rows(
    t: &Terminal,
    target: PasteTarget,
    rect: layout::Rect,
    screen_lines: usize,
) -> (usize, usize) {
    let pane = t
        .tabs_ref(target.group)
        .and_then(|tabs| tabs.get(target.tab))
        .and_then(|tab| tab.pane_entry(target.pane));
    if let Some(rv) = pane.and_then(|pane| replay_viewport_for_pane(t, pane, rect)) {
        (
            rv.skip_top,
            screen_lines
                .saturating_sub(rv.skip_top)
                .min(rv.visible_lines)
                .max(1),
        )
    } else {
        (0, screen_lines)
    }
}

pub(crate) fn pane_scroll_position(t: &Terminal, target: PasteTarget) -> Option<(usize, usize)> {
    let tab = t
        .tabs_ref(target.group)
        .and_then(|tabs| tabs.get(target.tab))?;
    let pane = tab.pane_entry(target.pane)?;
    let display_offset = pane.session.with_term(|term| term.grid().display_offset());
    let skip_top = if pane.session.is_replay() {
        let area = t
            .group_areas()
            .into_iter()
            .find(|area| area.id == target.group)
            .map(|area| area.panes)?;
        let (panes, _) = t.effective_pane_layout(target.group, target.tab, tab, area);
        panes
            .into_iter()
            .find(|(id, _)| *id == target.pane)
            .and_then(|(_, rect)| replay_viewport_for_pane(t, pane, rect))
            .map_or(0, |rv| rv.skip_top)
    } else {
        0
    };
    Some((display_offset, skip_top))
}

pub(crate) fn scroll_pane_checked(t: &Terminal, target: PasteTarget, delta: i32) -> bool {
    let before = pane_scroll_position(t, target);
    scroll_pane(t, target, delta);
    let after = pane_scroll_position(t, target);
    before.is_some() && before != after
}

pub(crate) fn scroll_pane(t: &Terminal, target: PasteTarget, delta: i32) {
    if delta == 0 {
        return;
    }
    let Some(tab) = t
        .tabs_ref(target.group)
        .and_then(|tabs| tabs.get(target.tab))
    else {
        return;
    };
    let Some(pane) = tab.pane_entry(target.pane) else {
        return;
    };
    if !pane.session.is_replay() {
        pane.session.scroll(Scroll::Delta(delta));
        return;
    }
    let Some(area) = t
        .group_areas()
        .into_iter()
        .find(|area| area.id == target.group)
        .map(|area| area.panes)
    else {
        return;
    };
    let (panes, _) = t.effective_pane_layout(target.group, target.tab, tab, area);
    let Some((_, rect)) = panes.into_iter().find(|(id, _)| *id == target.pane) else {
        return;
    };
    let Some(rv) = replay_viewport_for_pane(t, pane, rect) else {
        pane.session.scroll(Scroll::Delta(delta));
        return;
    };
    if rv.overflow == 0 {
        pane.session.scroll(Scroll::Delta(delta));
        return;
    }
    scroll_replay_delta(&pane.session, &pane.replay_view_top, rv, delta);
}

fn scroll_replay_delta(
    session: &Session,
    pinned: &Cell<Option<usize>>,
    rv: ReplayViewport,
    delta: i32,
) {
    if delta > 0 {
        let up = delta as usize;
        if rv.display_offset == 0 {
            let consumed = up.min(rv.skip_top);
            let new_skip = rv.skip_top - consumed;
            pinned.set(Some(new_skip));
            let rest = up - consumed;
            if rest > 0 {
                session.scroll(Scroll::Delta(rest.min(i32::MAX as usize) as i32));
            }
        } else {
            pinned.set(Some(0));
            session.scroll(Scroll::Delta(delta));
        }
    } else {
        let down = delta.unsigned_abs() as usize;
        let from_history = down.min(rv.display_offset);
        if from_history > 0 {
            session.scroll(Scroll::Delta(-(from_history.min(i32::MAX as usize) as i32)));
        }
        let rest = down - from_history;
        if rv.display_offset == from_history && rest > 0 {
            let new_skip = rv.skip_top.saturating_add(rest).min(rv.overflow);
            let auto_skip = if rv.display_offset == 0 {
                rv.auto_skip_top
            } else {
                replay_live_auto_skip_top(session, rv.visible_lines)
            };
            if new_skip == auto_skip && (rv.display_offset > 0 || rv.skip_top < auto_skip) {
                pinned.set(None);
            } else {
                pinned.set(Some(new_skip));
            }
        } else if rv.display_offset > from_history {
            pinned.set(Some(0));
        }
    }
}

fn reveal_replay_search_match(t: &Terminal, owner: find::Owner) {
    let Some(line) = t.search.current_line(owner) else {
        return;
    };
    let Some(area) = t
        .group_areas()
        .into_iter()
        .find(|area| area.id == t.focus)
        .map(|area| area.panes)
    else {
        return;
    };
    let tab = &t.tabs[t.active];
    let Some(pane) = tab.pane_entry(tab.active_pane) else {
        return;
    };
    if !pane.session.is_replay() {
        return;
    }
    let (panes, _) = t.effective_pane_layout(t.focus, t.active, tab, area);
    let Some((_, rect)) = panes.into_iter().find(|(id, _)| *id == pane.id) else {
        return;
    };
    let Some(rv) = replay_viewport_for_pane(t, pane, rect) else {
        return;
    };
    if rv.overflow == 0 {
        return;
    }
    let visual_row = line + rv.display_offset as i32 - rv.skip_top as i32;
    if visual_row < 0 {
        scroll_replay_delta(&pane.session, &pane.replay_view_top, rv, -visual_row);
    } else if visual_row >= rv.visible_lines as i32 {
        let down = visual_row - (rv.visible_lines as i32 - 1);
        scroll_replay_delta(&pane.session, &pane.replay_view_top, rv, -down);
    }
}

/// The scrollbar of pane `id` of group `group`, or `None` when the pane has no scrollback.
fn scrollbar_in(t: &Terminal, group: usize, id: usize) -> Option<Scrollbar> {
    let (tabs, active) = t.tabs_of(group)?;
    let tab = tabs.get(active)?;
    let pane = tab.pane_entry(id)?;
    let area = t
        .group_areas()
        .into_iter()
        .find(|area| area.id == group)?
        .panes;
    let (panes, _) = t.effective_pane_layout(group, active, tab, area);
    let rect = panes.into_iter().find(|(pane, _)| *pane == id)?.1;
    let (history, offset, lines) = if let Some(rv) = replay_viewport_for_pane(t, pane, rect) {
        (
            rv.history as i32 + rv.overflow as i32,
            rv.display_offset as i32 + (rv.overflow - rv.skip_top) as i32,
            rv.visible_lines as f32,
        )
    } else {
        pane.session.with_term(|term| {
            (
                term.grid().history_size() as i32,
                term.grid().display_offset() as i32,
                term.screen_lines() as f32,
            )
        })
    };
    if history <= 0 {
        return None;
    }
    let scale = t.scale;
    let strip_w = SCROLLBAR_STRIP * scale;
    let strip = layout::Rect {
        x: rect.x + rect.w - strip_w - SCROLLBAR_MARGIN * scale,
        y: rect.y,
        w: strip_w,
        h: rect.h,
    };
    let inset = 4.0 * scale;
    let track_top = rect.y + inset;
    let track_h = (rect.h - 2.0 * inset).max(0.0);
    let thumb_h = (track_h * lines / (history as f32 + lines))
        .clamp((SCROLLBAR_MIN_THUMB * scale).min(track_h), track_h);
    let thumb_w = SCROLLBAR_THIN * scale;
    let top_fraction = (history - offset) as f32 / history as f32;
    let thumb = layout::Rect {
        x: strip.x + (strip_w - thumb_w) / 2.0,
        y: track_top + (track_h - thumb_h) * top_fraction,
        w: thumb_w,
        h: thumb_h,
    };
    Some(Scrollbar {
        strip,
        thumb,
        offset,
        track_top,
        track_h,
        history,
    })
}

fn row_bounds_for_area(
    session: usize,
    area: &GroupArea,
    scale: f32,
    active_stack: Option<u64>,
    level: Option<u64>,
) -> chrome::RowBounds {
    chrome::RowBounds {
        session,
        group: area.id,
        level,
        x: f64::from(area.area.x / scale),
        y: f64::from(area.area.y / scale)
            + if level.is_some() {
                f64::from(chrome::lower_tab_row_offset(scale))
            } else {
                0.0
            },
        width: f64::from(area.area.w / scale),
        height: f64::from(if level.is_some() {
            chrome::lower_tab_row_height(scale)
        } else if active_stack.is_some() {
            chrome::lower_tab_row_offset(scale)
        } else {
            chrome::tab_row_height(scale)
        }),
    }
}

fn divider_contains(rect: layout::Rect, x: f32, y: f32, slack: f32) -> bool {
    x >= rect.x - slack
        && x < rect.x + rect.w + slack
        && y >= rect.y - slack
        && y < rect.y + rect.h + slack
}

/// The divider under a point in device pixels, with a few pixels of slack for the pointer.
pub(crate) fn divider_at(t: &Terminal, x: f32, y: f32) -> Option<layout::Divider> {
    let slack = DIVIDER_SLACK * t.scale;
    let tab = &t.tabs[t.active];
    let (_, dividers) = t.effective_pane_layout(t.focus, t.active, tab, viewport_rect(t));
    dividers
        .into_iter()
        .find(|d| divider_contains(d.rect, x, y, slack))
}

/// The pane divider under a point in device pixels across all visible groups.
pub(crate) fn pane_divider_at(t: &Terminal, x: f32, y: f32) -> Option<layout::Divider> {
    let slack = DIVIDER_SLACK * t.scale;
    for area in t.group_areas() {
        let Some((tabs, active)) = t.tabs_of(area.id) else {
            continue;
        };
        let Some(tab) = tabs.get(active) else {
            continue;
        };
        let (_, dividers) = t.effective_pane_layout(area.id, active, tab, area.panes);
        if let Some(divider) = dividers
            .into_iter()
            .find(|d| divider_contains(d.rect, x, y, slack))
        {
            return Some(divider);
        }
    }
    None
}

/// Cursor name to show over the terminal area at device-pixel point `(px, py)`.
pub(crate) fn pointer_cursor_name(
    t: &Terminal,
    px: f32,
    py: f32,
    on_bar: bool,
    reported: bool,
) -> &'static str {
    if t.bar_dragging.get() {
        return "grabbing";
    }
    if let Some(vertical) = t.divider_dragging.get() {
        return if vertical { "col-resize" } else { "row-resize" };
    }
    match group_divider_at(t, px, py).or_else(|| pane_divider_at(t, px, py)) {
        Some(divider) if divider.vertical => "col-resize",
        Some(_) => "row-resize",
        None if on_bar => "pointer",
        // The tab rows cover the top of the area: an arrow there, not the I-beam.
        None if t.tab_row_at(px, py) => "default",
        None if reported => "default",
        None => "text",
    }
}

/// Refreshes the terminal area's pointer cursor for device-pixel point `(px, py)`.
pub(crate) fn sync_pointer_cursor_px(
    area: &gtk4::GLArea,
    t: &Terminal,
    px: f32,
    py: f32,
    state: gdk::ModifierType,
) {
    let hovered = pane_at(t, px, py).map(|(id, _)| id);
    let on_bar = t.behavior.scrollbar
        && hovered
            .and_then(|id| scrollbar_of(t, id))
            .is_some_and(|bar| bar.strip.contains(px, py));
    let reported = !state.contains(gdk::ModifierType::SHIFT_MASK)
        && t.session_under(px, py)
            .is_some_and(|session| mouse::reporting(session.with_term(|term| *term.mode())));
    let name = pointer_cursor_name(t, px, py, on_bar, reported);
    area.set_cursor(gdk::Cursor::from_name(name, None).as_ref());
}

fn group_min_extent(
    row_spaces: &HashMap<usize, f32>,
    scale: f32,
    ui_scale: f32,
    group_id: usize,
    vertical: bool,
    preferred: bool,
) -> f32 {
    if vertical {
        let base = if preferred {
            MIN_GROUP_WIDTH_PREF
        } else {
            MIN_GROUP_WIDTH_HARD
        };
        (base * ui_scale * scale).round()
    } else {
        let row = row_spaces.get(&group_id).copied().unwrap_or(0.0);
        if preferred {
            row + (MIN_GROUP_PANE_HEIGHT * scale).round()
        } else {
            row
        }
    }
}

/// Focuses the group under device-pixel point `(x, y)`, and the pane under it in that group.
/// Returns true when the focused group or pane changed, so titles can follow it.
pub(crate) fn focus_at(t: &mut Terminal, x: f32, y: f32) -> bool {
    let Some(group) = t.group_at(x, y) else {
        return false;
    };
    let mut changed = group != t.focus;
    if changed {
        t.focus_group(group);
    }
    let pane = {
        let tab = &t.tabs[t.active];
        let (panes, _) = t.effective_pane_layout(t.focus, t.active, tab, viewport_rect(t));
        panes
            .into_iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(id, _)| id)
    };
    if let Some(id) = pane {
        changed |= t.tabs[t.active].active_pane != id;
        focus_pane(t, id);
    }
    changed
}

/// Whether there are multiple split panes or split tab groups that can be maximized.
pub(crate) fn can_zoom(t: &Terminal) -> bool {
    t.can_zoom()
}

/// Whether the focused pane is currently maximized across the workspace.
pub(crate) fn is_zoomed(t: &Terminal) -> bool {
    t.is_zoomed()
}

/// Whether the active tab is split into several panes.
pub(crate) fn has_several_panes(t: &Terminal) -> bool {
    t.tabs[t.active].panes.len() > 1
}

/// Whether the focused pane has another pane next to it on `side`.
pub(crate) fn has_pane_beside(t: &Terminal, side: layout::Side) -> bool {
    let tab = &t.tabs[t.active];
    let (panes, _) = t.effective_pane_layout(t.focus, t.active, tab, viewport_rect(t));
    layout::neighbor(&panes, tab.active_pane, side).is_some()
}

/// Makes pane `id` the focused one of the active tab.
pub(crate) fn focus_pane(t: &mut Terminal, id: usize) {
    let tab = &mut t.tabs[t.active];
    if tab.pane(id).is_some() {
        tab.active_pane = id;
    }
}

/// Whether the device-pixel point `(x, y)` lies in a group's area but not in its panes: that
/// is the band of its tab rows.
fn in_tab_rows(areas: impl IntoIterator<Item = GroupArea>, x: f32, y: f32) -> bool {
    areas
        .into_iter()
        .any(|group| group.area.contains(x, y) && !group.panes.contains(x, y))
}

/// The line between two groups under device-pixel point `(x, y)`, if there is one.
pub(crate) fn group_divider_at(t: &Terminal, x: f32, y: f32) -> Option<layout::Divider> {
    let slack = DIVIDER_SLACK * t.scale;
    let full = layout::Rect {
        x: 0.0,
        y: 0.0,
        w: t.viewport[0],
        h: t.viewport[1],
    };
    let (_, dividers) = t.arrangement.layout(full, t.behavior.divider_width);
    dividers
        .into_iter()
        .find(|d| divider_contains(d.rect, x, y, slack))
}

fn clamp_group_arrangement(t: &mut Terminal, target: Option<(usize, f32)>) {
    if !t.viewport[0].is_finite()
        || !t.viewport[1].is_finite()
        || t.viewport[0] <= 0.0
        || t.viewport[1] <= 0.0
    {
        return;
    }
    let full = layout::Rect {
        x: 0.0,
        y: 0.0,
        w: t.viewport[0],
        h: t.viewport[1],
    };
    let thickness = t.behavior.divider_width;
    let row_spaces = t.group_row_spaces();
    let scale = t.scale;
    let ui_scale = settings::interface_scale_factor().max(1.0);
    let pref_min = |id: usize, vertical: bool| {
        group_min_extent(&row_spaces, scale, ui_scale, id, vertical, true)
    };
    let hard_min = |id: usize, vertical: bool| {
        group_min_extent(&row_spaces, scale, ui_scale, id, vertical, false)
    };
    if let Some((index, raw_ratio)) = target {
        t.arrangement
            .clamp_ratio_at(index, full, thickness, raw_ratio, &pref_min, &hard_min);
    } else {
        t.arrangement
            .clamp_ratios(full, thickness, &pref_min, &hard_min);
    }
}

/// Moves the line between two groups to the pointer, keeping each group large enough for its tab
/// bars, and resizes the panes of each group.
pub(crate) fn drag_group_divider(t: &mut Terminal, index: usize, x: f32, y: f32) {
    if !t.viewport[0].is_finite()
        || !t.viewport[1].is_finite()
        || t.viewport[0] <= 0.0
        || t.viewport[1] <= 0.0
    {
        return;
    }
    let full = layout::Rect {
        x: 0.0,
        y: 0.0,
        w: t.viewport[0],
        h: t.viewport[1],
    };
    let thickness = t.behavior.divider_width;
    let (_, dividers) = t.arrangement.layout(full, thickness);
    let Some(divider) = dividers.into_iter().find(|d| d.index == index) else {
        return;
    };
    let raw_ratio = layout::ratio_for_drag(&divider, x, y);
    clamp_group_arrangement(t, Some((index, raw_ratio)));
    fit_grid(t);
}

/// Clamps all group split ratios so no group's tab bar(s) are crossed or crushed.
pub(crate) fn clamp_group_ratios(t: &mut Terminal) {
    clamp_group_arrangement(t, None);
}

pub(crate) fn drag_divider(t: &mut Terminal, index: usize, x: f32, y: f32) {
    if t.is_zoomed() {
        return;
    }
    let Some(divider) = t.tabs[t.active]
        .layout
        .layout(viewport_rect(t), t.behavior.divider_width)
        .1
        .into_iter()
        .find(|d| d.index == index)
    else {
        return;
    };
    let ratio = layout::ratio_for_drag(&divider, x, y);
    t.tabs[t.active].layout.set_ratio(index, ratio);
    fit_grid(t);
}

/// The glyph atlas for `font` at `points`, with the configured spacing added to the cells.
fn load_atlas(
    font: &settings::FontSettings,
    points: f32,
    scale: f32,
) -> Result<Atlas, korterm_render::atlas::AtlasError> {
    Ok(
        Atlas::from_family(&font.family, font_pixels(points, scale))?
            .with_spacing(font.line_spacing * scale, font.letter_spacing * scale),
    )
}

/// Changes the font size of the focused pane and the grid it shows. The other panes keep theirs.
/// If the font cannot be loaded at the new size, the current size stays in use.
fn set_font_points(area: &gtk4::GLArea, t: &mut Terminal, points: f32) {
    set_font_points_for_pane(area, t, points, None);
}

/// Changes the font size of the pane under the pointer, or the focused pane when no target is
/// provided. Pointer targeting keeps Ctrl+wheel consistent with scrolling and middle-click paste.
fn set_font_points_for_pane(
    area: &gtk4::GLArea,
    t: &mut Terminal,
    points: f32,
    target: Option<usize>,
) {
    let points = points.clamp(MIN_FONT_POINTS, MAX_FONT_POINTS);
    let active = t.active;
    let focused = target.unwrap_or(t.tabs[active].active_pane);
    let Some(index) = t.tabs[active]
        .panes
        .iter()
        .position(|pane| pane.id == focused)
    else {
        return;
    };
    if (points - t.tabs[active].panes[index].points).abs() < f32::EPSILON {
        return;
    }
    if !ensure_atlas(t, points) {
        return;
    }
    t.tabs[active].panes[index].points = points;
    fit_grid(t);
    area.queue_render();
}

pub(crate) fn sanitize_target_label(raw: &str) -> String {
    raw.split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or(raw)
        .chars()
        .filter(|ch| {
            !ch.is_control()
                && !matches!(
                    *ch,
                    '\u{061c}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{2028}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{feff}'
                )
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn format_target_metadata(tab_num: usize, pane: &Pane, tab: &Tab) -> String {
    let pane_num = pane.id + 1;
    let session_id = pane.session.identity();
    let label = tab
        .custom_title
        .as_deref()
        .or(tab.ssh_alias.as_deref())
        .map(sanitize_target_label)
        .filter(|s| !s.is_empty());
    if i18n::is_russian() {
        match label {
            Some(label) => {
                format!(
                    "Цель: вкладка {tab_num} · панель {pane_num} · сеанс {session_id} · {label}"
                )
            }
            None => format!("Цель: вкладка {tab_num} · панель {pane_num} · сеанс {session_id}"),
        }
    } else {
        match label {
            Some(label) => {
                format!("Target: tab {tab_num} · pane {pane_num} · session {session_id} · {label}")
            }
            None => format!("Target: tab {tab_num} · pane {pane_num} · session {session_id}"),
        }
    }
}

/// Builds a confirmation target description solely from KorTerm-owned metadata (never OSC titles).
#[cfg(test)]
fn format_quick_target_detail(t: &Terminal, pane: &Pane) -> String {
    format_target_metadata(t.active + 1, pane, &t.tabs[t.active])
}

/// Builds a confirmation target description for a bound live target using KorTerm-owned metadata.
fn format_bound_target_detail(t: &Terminal, bound: BoundPasteTarget) -> Option<String> {
    t.resolve_bound_target(bound)
        .map(|(tab_index, tab, pane)| format_target_metadata(tab_index + 1, pane, tab))
}

fn target_mismatch_message(t: &Terminal, identity: u64) -> String {
    if t.has_live_session(identity) {
        i18n::text(
            "Switch back to the confirmed terminal tab and pane to send, or cancel.",
            "Вернитесь на подтверждённую вкладку и панель терминала для отправки или отмените действие.",
        )
        .to_string()
    } else {
        i18n::text(
            "The target terminal session has closed. Copy any edits you need and cancel.",
            "Целевой сеанс терминала закрылся. При необходимости скопируйте текст и отмените действие.",
        )
        .to_string()
    }
}

fn copy_selection_from_key(area: &gtk4::GLArea, t: &Terminal) {
    pointer::copy_selection(area, t, false);
}

fn paste(area: &gtk4::GLArea, terminal: Shared) {
    let Some(bound) = terminal.borrow().bind_paste_target(None) else {
        return;
    };
    read_into_terminal(
        area.clipboard(),
        None,
        terminal,
        area_window(area),
        area.downgrade(),
        bound,
    );
}

/// The window the area is in, which parents the Advanced Paste dialog.
fn area_window(area: &gtk4::GLArea) -> Option<gtk4::Window> {
    area.root()?.downcast::<gtk4::Window>().ok()
}

/// Pastes the primary selection, as middle click does on X11. If no application owns PRIMARY,
/// fall back to the regular clipboard so `copy-on-select: clipboard` remains pasteable by wheel.
pub(crate) fn paste_primary(area: &gtk4::GLArea, terminal: Shared, x: f64, y: f64) {
    // The pane under the pointer takes the paste, whether or not it has the focus.
    let bound = {
        let t = terminal.borrow();
        let target = t.pane_target_at(x as f32 * t.scale, y as f32 * t.scale);
        t.bind_paste_target(target)
    };
    let Some(bound) = bound else {
        return;
    };
    read_into_terminal(
        area.display().primary_clipboard(),
        Some(area.clipboard()),
        terminal,
        area_window(area),
        area.downgrade(),
        bound,
    );
}

fn read_into_terminal(
    clipboard: gdk::Clipboard,
    fallback: Option<gdk::Clipboard>,
    terminal: Shared,
    parent: Option<gtk4::Window>,
    area: glib::WeakRef<gtk4::GLArea>,
    bound: BoundPasteTarget,
) {
    clipboard.read_text_async(None::<&gio::Cancellable>, move |result| match result {
        Ok(Some(text)) if !text.is_empty() => {
            deliver_paste(&terminal, parent, area, text.to_string(), bound);
        }
        _ => {
            if let Some(fallback) = fallback {
                read_into_terminal(fallback, None, terminal, parent, area, bound);
            }
        }
    });
}

fn has_other_modal_for(parent: &gtk4::Window) -> bool {
    confirm_overlay::is_active(parent)
        || modal::is_command_confirm_active(parent)
        || modal::has_modal_transient(parent)
}

/// Pastes `text`. With `paste-confirm` on, multi-line text is first shown in the Advanced Paste
/// dialog, where it can be edited and transformed.
fn deliver_paste(
    terminal: &Shared,
    parent: Option<gtk4::Window>,
    area: glib::WeakRef<gtk4::GLArea>,
    text: String,
    bound: BoundPasteTarget,
) {
    let (confirm, settings, family, points, target_detail) = {
        let t = terminal.borrow();
        let Some(pane) = t.resolve_bound_paste(bound) else {
            return;
        };
        (
            t.settings.paste_confirm,
            t.settings.clone(),
            t.font.family.clone(),
            pane.points,
            format_bound_target_detail(&t, bound),
        )
    };
    let multiline = text.contains(['\n', '\r']);
    if confirm && multiline {
        let Some(parent) = parent else {
            // Fail closed: never send unconfirmed multi-line paste when no parent window can host
            // the required Advanced Paste confirmation dialog.
            return;
        };
        if modal::present_command_confirm(&parent) {
            return;
        }
        if has_other_modal_for(&parent) {
            return;
        }
        let shared = Rc::clone(terminal);
        paste_dialog::open(
            &parent,
            &text,
            target_detail.as_deref(),
            &settings,
            &family,
            points,
            Rc::new(move |edited| {
                let outcome = try_write_paste_to_bound(&shared.borrow(), &edited, bound);
                if outcome.is_ok() {
                    if let Some(area) = area.upgrade() {
                        area.queue_render();
                        area.grab_focus();
                    }
                }
                outcome
            }),
        );
    } else if try_write_paste_to_bound(&terminal.borrow(), &text, bound).is_ok() {
        if let Some(area) = area.upgrade() {
            area.queue_render();
        }
    }
}

/// Writes `text` to the confirmed live `bound` target, refusing if the workspace, visible tab,
/// pane, or session identity changed, exited, or closed.
fn try_write_paste_to_bound(
    t: &Terminal,
    text: &str,
    bound: BoundPasteTarget,
) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    let Some(pane) = t.resolve_bound_paste(bound) else {
        return Err(target_mismatch_message(t, bound.identity));
    };
    let session = &pane.session;
    let bracketed = session.with_term(|term| term.mode().contains(TermMode::BRACKETED_PASTE));
    // A paste jumps back to the live screen like typing does, so its output is not left off screen.
    if t.behavior.scroll_on_keystroke {
        session.scroll(Scroll::Bottom);
    }
    session.write(input::paste_bytes(text, bracketed));
    Ok(())
}

/// Builds and draws the frame using the same framebuffer size as pane layout.
fn draw(t: &mut Terminal) {
    let viewport = t.viewport;
    if viewport[0] <= 0.0 || viewport[1] <= 0.0 {
        return;
    }
    // A frame that shows output after a key press closes the trace for that key.
    if let (Some(key), Some(wakeup)) = (t.trace_key, t.trace_wakeup) {
        let now = Instant::now();
        eprintln!(
            "korterm trace: key->frame {:.1} ms, pty->frame {:.1} ms",
            (now - key).as_secs_f64() * 1000.0,
            (now - wakeup).as_secs_f64() * 1000.0
        );
        t.trace_key = None;
        t.trace_wakeup = None;
    }
    ensure_tab_atlases(t);
    let owner = owner_of(t);
    let focus = t.focus;
    let scale = t.scale;
    let padding = [(t.behavior.padding * scale).round(); 2];
    let divider_width = t.behavior.divider_width;
    let full = layout::Rect {
        x: 0.0,
        y: 0.0,
        w: viewport[0],
        h: viewport[1],
    };
    let areas = t.group_areas();
    let (_, group_dividers) = t.arrangement.layout(full, divider_width);
    let show_cursor = t.blink_on || !t.behavior.cursor_blink;
    // Scrollbars: every pane shows its thin thumb; the hovered one belongs to the focused group.
    let mut bars: Vec<(usize, usize, Scrollbar)> = Vec::new();
    if t.behavior.scrollbar {
        for group in &areas {
            let Some((tabs, active)) = t.tabs_of(group.id) else {
                continue;
            };
            let Some(tab) = tabs.get(active) else {
                continue;
            };
            let (panes, _) = t.effective_pane_layout(group.id, active, tab, group.panes);
            for (pane, _) in panes {
                if let Some(bar) = scrollbar_in(t, group.id, pane) {
                    bars.push((group.id, pane, bar));
                }
            }
        }
    }
    let marks = {
        let Terminal {
            search,
            tabs,
            groups,
            active,
            ..
        } = &mut *t;
        group_tabs(focus, tabs, *active, groups.as_slice(), focus).and_then(|(tabs, active)| {
            let tab = tabs.get(active)?;
            tab.pane(tab.active_pane)
                .and_then(|session| search.marks(session, owner))
        })
    };
    let bar_pane = t.bar_pane;
    // While a menu is open the pointer is over the menu, not the pane: the track stays hidden, so
    // it cannot flicker with every event the menu's grab sends to the window.
    let menu_open = t.popup_open;
    let bar_alpha = if menu_open { 0.0 } else { t.bar_alpha };
    let bar_hot = !menu_open && (t.bar_hot || t.bar_dragging.get());
    let hint = t.group_hint;
    // The frame is cleared in the profile's background, so what no pane covers (the band behind
    // the tab rows, the edges) matches the terminal.
    let background_colour = t.palette.background;
    let background_colour_f = to_f32(background_colour);
    let divider_colour = to_f32(t.palette.divider);
    let Terminal {
        renderer,
        atlases,
        tabs,
        groups,
        active,
        palette,
        ..
    } = t;
    let palette: &Palette = palette;
    let Some(renderer) = renderer.as_mut() else {
        return;
    };
    renderer.begin_frame(viewport, background_colour_f);
    let mut vertices = Vec::new();
    for group in &areas {
        let Some((group_tabs, group_active)) =
            group_tabs(focus, tabs, *active, groups.as_slice(), group.id)
        else {
            continue;
        };
        let Some(tab) = group_tabs.get(group_active) else {
            continue;
        };
        let background = to_f32(palette.background);
        let pane_zoomed = tab.zoomed && tab.layout.leaves().len() > 1;
        let (panes, dividers) = if pane_zoomed {
            (vec![(tab.active_pane, group.panes)], Vec::new())
        } else {
            tab.layout.layout(group.panes, divider_width)
        };
        for &(id, rect) in &panes {
            let Some(pane) = tab.panes.iter().find(|pane| pane.id == id) else {
                continue;
            };
            let key = atlas_key(pane.points);
            let Some(atlas) = atlases.get_mut(&key) else {
                continue;
            };
            let focused = group.id == focus && id == tab.active_pane;
            let marks = if focused { marks.as_ref() } else { None };
            let snap = snapshot(&pane.session, palette, focused, marks);
            let (shown_cells, shown_lines, cursor) = if pane.session.is_replay() {
                let pad_both = padding[1] * 2.0;
                let visible_lines =
                    grid_size(atlas.metrics(), rect.w - pad_both, rect.h - pad_both).1;
                let rv = compute_replay_viewport(
                    snap.lines,
                    visible_lines,
                    snap.history,
                    snap.display_offset,
                    snap.alt_screen,
                    snap.last_content_row,
                    snap.cursor_row,
                    pane.replay_view_top.get(),
                );
                if rv.overflow == 0 {
                    pane.replay_view_top.set(None);
                }
                let start = rv
                    .skip_top
                    .saturating_mul(snap.columns)
                    .min(snap.cells.len());
                let shown_lines = snap.lines.saturating_sub(rv.skip_top).min(rv.visible_lines);
                (&snap.cells[start..], shown_lines, None)
            } else {
                (
                    snap.cells.as_slice(),
                    snap.lines,
                    if show_cursor { snap.cursor } else { None },
                )
            };
            let frame = Frame {
                columns: snap.columns,
                lines: shown_lines,
                cells: shown_cells,
                cursor,
                cursor_kind: snap.cursor_kind,
                cursor_color: to_f32(palette.cursor),
                cursor_text: to_f32(palette.background),
                padding,
            };
            build_vertices(&frame, atlas, &mut vertices);
            if let Some((_, _, bar)) = bars
                .iter()
                .find(|(gid, bar_id, _)| *gid == group.id && *bar_id == id)
            {
                let hovered = group.id == focus && bar_pane == Some(id);
                let rects = scrollbar_quads(
                    bar.relative_to(rect),
                    hovered,
                    hovered && bar_hot,
                    if hovered { bar_alpha } else { 0.0 },
                    background,
                    scale,
                    palette,
                );
                scene::append_solid(&rects, &mut vertices);
            }
            // The whole pane first, in its own tab's background: the grid covers whole cells
            // only, and the strip left over (and the whole frame's clear colour, which is the
            // default profile's) must not show in another colour.
            renderer.bind_atlas(key, atlas);
            let pane_background = [([rect.x, rect.y, rect.w, rect.h], background)];
            let mut pane_fill = Vec::new();
            scene::build_solid(&pane_background, &mut pane_fill);
            renderer.draw_region(&pane_fill, [rect.x, rect.y, rect.w, rect.h], viewport[1]);
            renderer.draw_region(&vertices, [rect.x, rect.y, rect.w, rect.h], viewport[1]);
        }
        if !dividers.is_empty() {
            let rects: Vec<([f32; 4], [f32; 4])> = dividers
                .iter()
                .map(|d| {
                    (
                        [d.rect.x, d.rect.y, d.rect.w, d.rect.h],
                        to_f32(palette.divider),
                    )
                })
                .collect();
            scene::build_solid(&rects, &mut vertices);
            renderer.draw_region(&vertices, [0.0, 0.0, viewport[0], viewport[1]], viewport[1]);
        }
    }
    // Lines between groups, and the edge a dragged tab would start a new group at.
    if !group_dividers.is_empty() {
        let rects: Vec<([f32; 4], [f32; 4])> = group_dividers
            .iter()
            .map(|d| ([d.rect.x, d.rect.y, d.rect.w, d.rect.h], divider_colour))
            .collect();
        scene::build_solid(&rects, &mut vertices);
        renderer.draw_region(&vertices, [0.0, 0.0, viewport[0], viewport[1]], viewport[1]);
    }
    if let Some((group, side)) = hint {
        if let Some(area) = areas.iter().find(|area| area.id == group) {
            // A split leaves at least two groups, so their tab rows show even when the bar of a
            // single tab is hidden.
            let hint_panes = split_hint_panes(area.area, side, tab_row_space(scale, true));
            let colour = blend_over(background_colour_f, divider_colour, SPLIT_HINT_ALPHA);
            let rects = [(
                [hint_panes.x, hint_panes.y, hint_panes.w, hint_panes.h],
                colour,
            )];
            scene::build_solid(&rects, &mut vertices);
            renderer.draw_region(&vertices, [0.0, 0.0, viewport[0], viewport[1]], viewport[1]);
        }
    }
    renderer.flush();
}

/// Makes the glyph atlas for every font size in use, in every group.
fn ensure_tab_atlases(t: &mut Terminal) {
    let sizes: Vec<f32> = t
        .tabs
        .iter()
        .chain(t.groups.iter().flat_map(|group| group.tabs.iter()))
        .flat_map(|tab| tab.panes.iter().map(|pane| pane.points))
        .collect();
    for points in sizes {
        ensure_atlas(t, points);
    }
}

/// Strength of the tint over the half of a pane where a dragged tab would go.
const SPLIT_HINT_ALPHA: f32 = 0.35;

/// How long the scrollbar takes to fade in and to fade out, in seconds. It appears quickly and
/// leaves slowly, as the overlay scrollbars of GTK (used by Tilix) do.
const BAR_FADE_IN_SECS: f32 = 0.18;
const BAR_FADE_OUT_SECS: f32 = 0.45;
/// How long the scrollbar stays after the pointer last moved over the pane.
const BAR_IDLE_SECS: f32 = 1.2;
/// Gap between the scrollbar and the edge of its pane, so it does not merge with the divider.
const SCROLLBAR_MARGIN: f32 = 3.0;

/// Whether the scrollbar should be visible now: the pointer is over a pane that moved recently,
/// or over the scrollbar itself.
fn bar_target(t: &Terminal) -> f32 {
    let recent = t.bar_motion_at.elapsed().as_secs_f32() < BAR_IDLE_SECS;
    let visible = t.behavior.scrollbar
        && !t.popup_open
        && t.hovered_pane.is_some()
        && (recent || t.bar_hot || t.bar_dragging.get());
    if visible {
        1.0
    } else {
        0.0
    }
}

/// Starts fading the scrollbar towards its target (see `bar_target`). One timer runs at a time.
fn start_bar_fade(area: &gtk4::GLArea, terminal: &Shared) {
    {
        let mut t = terminal.borrow_mut();
        if t.bar_fading {
            return;
        }
        t.bar_fading = true;
    }
    let area = area.clone();
    let terminal = Rc::clone(terminal);
    let mut last = Instant::now();
    glib::timeout_add_local(Duration::from_millis(16), move || {
        let now = Instant::now();
        let elapsed = (now - last).as_secs_f32();
        last = now;
        let done = {
            let mut t = terminal.borrow_mut();
            let target = bar_target(&t);
            let secs = if t.bar_alpha < target {
                BAR_FADE_IN_SECS
            } else {
                BAR_FADE_OUT_SECS
            };
            let step = elapsed / secs;
            t.bar_alpha = if t.bar_alpha < target {
                (t.bar_alpha + step).min(target)
            } else {
                (t.bar_alpha - step).max(target)
            };
            let done = t.bar_alpha == target;
            if done {
                t.bar_fading = false;
            }
            done
        };
        area.queue_render();
        if done {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// The scrollbar of one pane as solid rectangles. Every pane shows a thin thumb. The pane under the
/// pointer also shows its track, faded in by `track_alpha`, and a wider, darker thumb while the
/// pointer is over the strip (`hot`).
fn scrollbar_quads(
    bar: Scrollbar,
    hovered: bool,
    hot: bool,
    track_alpha: f32,
    background: [f32; 4],
    scale: f32,
    palette: &Palette,
) -> Vec<([f32; 4], [f32; 4])> {
    let mut rects = Vec::new();
    let strip = bar.strip;
    if hovered && track_alpha > 0.0 {
        let width = SCROLLBAR_WIDE * scale;
        let track = layout::Rect {
            x: strip.x + (strip.w - width) / 2.0,
            y: bar.track_top,
            w: width,
            h: bar.track_h,
        };
        push_pill(
            &mut rects,
            track,
            blend_over(background, to_f32(palette.scrollbar_track), track_alpha),
        );
    }
    let (width, colour) = if hot {
        (SCROLLBAR_WIDE * scale, to_f32(palette.scrollbar_hot))
    } else {
        (SCROLLBAR_THIN * scale, to_f32(palette.scrollbar_thumb))
    };
    let thumb = layout::Rect {
        x: strip.x + (strip.w - width) / 2.0,
        y: bar.thumb.y,
        w: width,
        h: bar.thumb.h,
    };
    push_pill(&mut rects, thumb, colour);
    rects
}

/// `colour` drawn at `alpha` over `background`, as an opaque colour: the renderer does not blend.
fn blend_over(background: [f32; 4], colour: [f32; 4], alpha: f32) -> [f32; 4] {
    let mix = |b: f32, c: f32| b + (c - b) * alpha;
    [
        mix(background[0], colour[0]),
        mix(background[1], colour[1]),
        mix(background[2], colour[2]),
        1.0,
    ]
}

/// Appends a rectangle with round ends (a pill) as solid quads: a body and stepped slices for the
/// caps. The renderer draws solid colours only, so the caps are a few steps rather than smooth.
fn push_pill(rects: &mut Vec<([f32; 4], [f32; 4])>, rect: layout::Rect, color: [f32; 4]) {
    const STEPS: u32 = 4;
    let radius = (rect.w / 2.0).min(rect.h / 2.0);
    if radius < 1.0 {
        rects.push(([rect.x, rect.y, rect.w, rect.h], color));
        return;
    }
    rects.push((
        [rect.x, rect.y + radius, rect.w, rect.h - 2.0 * radius],
        color,
    ));
    let slice = radius / STEPS as f32;
    for step in 0..STEPS {
        // Distance from the cap's centre to the middle of this slice, which sets the inset.
        let centre_dy = radius - (step as f32 + 0.5) * slice;
        let inset = radius - (radius * radius - centre_dy * centre_dy).max(0.0).sqrt();
        let width = rect.w - 2.0 * inset;
        let top = rect.y + step as f32 * slice;
        let bottom = rect.y + rect.h - (step as f32 + 1.0) * slice;
        rects.push(([rect.x + inset, top, width, slice], color));
        rects.push(([rect.x + inset, bottom, width, slice], color));
    }
}

/// What one pane shows this frame: its size in cells, the resolved cells and the cursor.
struct Snapshot {
    columns: usize,
    lines: usize,
    cells: Vec<CellPaint>,
    cursor: Option<(usize, usize)>,
    /// The shape the program asked for, or the `cursor-style` setting until it asks.
    cursor_kind: CursorKind,
    history: usize,
    display_offset: usize,
    alt_screen: bool,
    last_content_row: Option<usize>,
    cursor_row: Option<usize>,
}

/// The shape of the cursor from the `cursor-style` setting.
fn cursor_shape_of(style: CursorStyle) -> CursorShape {
    match style {
        CursorStyle::Block => CursorShape::Block,
        CursorStyle::Bar => CursorShape::Beam,
        CursorStyle::Underline => CursorShape::Underline,
    }
}

/// How the renderer draws a cursor of the given shape.
fn cursor_kind_of(shape: CursorShape) -> CursorKind {
    match shape {
        CursorShape::Underline => CursorKind::Underline,
        CursorShape::Beam => CursorKind::Bar,
        _ => CursorKind::Block,
    }
}

// The recorded cursor can be invisible (e.g. during prompts or synchronized screen updates),
// but its grid position still anchors automatic scrolling.
fn replay_cursor_row(line: i32, display_offset: usize, lines: usize) -> Option<usize> {
    let row = usize::try_from(line + display_offset as i32).ok()?;
    (row < lines).then_some(row)
}

fn snapshot(
    session: &Session,
    palette: &Palette,
    focused: bool,
    marks: Option<&find::Marks>,
) -> Snapshot {
    session.with_term(|term| {
        let columns = term.columns();
        let lines = term.screen_lines();
        let content = term.renderable_content();
        let blank = CellPaint {
            c: ' ',
            fg: to_f32(palette.foreground),
            bg: to_f32(palette.background),
        };
        let mut cells = vec![blank; columns * lines];
        let mut last_content_row = None;
        for indexed in content.display_iter {
            let line = indexed.point.line.0 + content.display_offset as i32;
            let col = indexed.point.column.0;
            if line < 0 || line as usize >= lines || col >= columns {
                continue;
            }
            let cell = indexed.cell;
            if cell.c != ' ' && !cell.c.is_control() {
                let row = line as usize;
                last_content_row = Some(last_content_row.map_or(row, |prev: usize| prev.max(row)));
            }
            let selected = content
                .selection
                .as_ref()
                .is_some_and(|range| range.contains(indexed.point));
            let (fg, bg) = (
                palette.resolve(cell.fg, content.colors),
                palette.resolve(cell.bg, content.colors),
            );
            let (fg, bg) = if selected {
                match palette.selection_background {
                    Some(background) => (palette.selection_foreground.unwrap_or(fg), background),
                    None => (bg, fg),
                }
            } else if cell.flags.contains(Flags::INVERSE) {
                (bg, fg)
            } else {
                (palette.readable(fg, bg, cell.c), bg)
            };
            let c = if cell.flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                cell.c
            };
            cells[line as usize * columns + col] = CellPaint {
                c,
                fg: to_f32(fg),
                bg: to_f32(bg),
            };
        }
        if let Some(marks) = marks {
            paint_matches(
                &mut cells,
                columns,
                lines,
                content.display_offset as i32,
                palette,
                marks,
            );
        }
        let cursor_row = replay_cursor_row(
            term.grid().cursor.point.line.0,
            content.display_offset,
            lines,
        );
        // A replay retains its cursor position for scrolling, not for rendering.
        let cursor =
            (focused && !session.is_replay() && content.cursor.shape != CursorShape::Hidden)
                .then(|| {
                    let line = content.cursor.point.line.0 + content.display_offset as i32;
                    let col = content.cursor.point.column.0;
                    (line >= 0 && (line as usize) < lines && col < columns)
                        .then_some((col, line as usize))
                })
                .flatten();
        Snapshot {
            columns,
            lines,
            cells,
            cursor,
            cursor_kind: cursor_kind_of(content.cursor.shape),
            history: term.grid().history_size(),
            display_offset: content.display_offset,
            alt_screen: term.mode().contains(TermMode::ALT_SCREEN),
            last_content_row,
            cursor_row,
        }
    })
}

/// Paints the matches that touch the visible rows. `offset` is the display offset, which turns
/// a grid line into a row of the screen.
fn paint_matches(
    cells: &mut [CellPaint],
    columns: usize,
    lines: usize,
    offset: i32,
    palette: &Palette,
    marks: &find::Marks,
) {
    if columns == 0 {
        return;
    }
    let text = to_f32(palette.background);
    let last_line = lines as i32 - 1 - offset;
    for found in &marks.matches {
        let background = to_f32(if marks.current.as_ref() == Some(found) {
            palette.search_current
        } else {
            palette.search_match
        });
        let (start, end) = (*found.start(), *found.end());
        for line in start.line.0.max(-offset)..=end.line.0.min(last_line) {
            let first = if line == start.line.0 {
                start.column.0
            } else {
                0
            };
            let last = if line == end.line.0 {
                end.column.0
            } else {
                columns - 1
            };
            let row = (line + offset) as usize;
            for col in first..=last.min(columns - 1) {
                let cell = &mut cells[row * columns + col];
                cell.bg = background;
                cell.fg = text;
            }
        }
    }
}

/// The active pane, as the search state identifies it.
fn owner_of(t: &Terminal) -> find::Owner {
    (t.active, t.tabs[t.active].active_pane)
}

/// The text-insertion (I-beam) pointer shown over the terminal grid.
fn pointer_cursor() -> Option<gdk::Cursor> {
    gdk::Cursor::from_name("text", None)
}

fn to_f32(rgb: Rgb) -> [f32; 4] {
    [
        rgb.r as f32 / 255.0,
        rgb.g as f32 / 255.0,
        rgb.b as f32 / 255.0,
        1.0,
    ]
}

fn local_session_options(settings: &Settings) -> SessionOptions {
    SessionOptions {
        shell: settings.resolved_command(),
        working_directory: settings.working_directory.clone(),
        scrollback_lines: Some(settings.resolved_scrollback()),
        protect_scrollback: settings.protect_scrollback,
        word_chars: Some(settings.selection_word_chars.clone()),
        cursor_shape: cursor_shape_of(settings.cursor_style),
        ..SessionOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_window_grid_fits_fractional_cells_at_multiple_scales() {
        let requested = settings::WindowGrid {
            columns: 101,
            rows: 33,
        };
        let padding = 8.0;
        for scale in [1.0, 2.0] {
            let metrics = korterm_render::CellMetrics {
                width: 8.25 * scale,
                height: 17.5 * scale,
                baseline: 13.0 * scale,
            };
            for visible in [false, true] {
                let (width, height) =
                    initial_grid_size(requested, metrics, scale, padding, visible);
                let pad = (padding * scale).round() * 2.0;
                let row = tab_row_space(scale, visible);
                assert_eq!(
                    grid_size(
                        metrics,
                        width as f32 * scale - pad,
                        height as f32 * scale - pad - row
                    ),
                    (usize::from(requested.columns), usize::from(requested.rows)),
                );
            }
        }
    }

    #[test]
    fn fit_grid_ignores_zero_viewport_and_spawn_options_uses_rect() {
        let mut terminal = headless_terminal();
        let initial = Session::spawn(SessionOptions {
            shell: Some(("/bin/sh".into(), vec!["-c".into(), "sleep 5".into()])),
            size: Some(TermSize::new(120, 36)),
            cell_size: Some((8, 16)),
            ..SessionOptions::default()
        })
        .expect("spawn sized session");
        terminal.tabs[0].panes[0].session = initial;
        terminal.viewport = [0.0, 0.0];
        fit_grid(&mut terminal);
        terminal.tabs[0].panes[0].session.with_term(|term| {
            assert_eq!(term.columns(), 120);
            assert_eq!(term.screen_lines(), 36);
        });
        terminal.tabs[0].panes[0].session.kill();

        let atlas = load_atlas(&terminal.font, terminal.default_points, 1.0).expect("load atlas");
        let metrics = atlas.metrics();
        terminal
            .atlases
            .insert(atlas_key(terminal.default_points), atlas);
        let pad = (terminal.behavior.padding * terminal.scale).round() * 2.0;
        let rect = layout::Rect {
            x: 0.0,
            y: 0.0,
            w: 100.0 * metrics.width + pad,
            h: 30.0 * metrics.height + pad,
        };
        let points = terminal.default_points;
        let options = spawn_options_for_rect(&mut terminal, rect, points);
        assert_eq!(options.size, Some(TermSize::new(100, 30)));
        assert_eq!(options.cell_size, Some(cell_pixels(metrics)));
    }

    #[test]
    fn tab_rows_are_the_group_area_above_the_panes() {
        let rect = |y: f32, h: f32| layout::Rect {
            x: 0.0,
            y,
            w: 800.0,
            h,
        };
        let areas = [
            GroupArea {
                id: 0,
                area: rect(0.0, 400.0),
                panes: rect(36.0, 364.0),
            },
            GroupArea {
                id: 1,
                area: rect(400.0, 300.0),
                panes: rect(436.0, 264.0),
            },
        ];
        // Top edge, the pill band and the gap under it are the row of a group.
        for (x, y) in [(1.0, 0.0), (400.0, 18.0), (799.0, 35.9), (401.0, 420.0)] {
            assert!(in_tab_rows(areas, x, y), "{x},{y}");
        }
        // The panes and everything outside the groups are not.
        for (x, y) in [
            (1.0, 36.0),
            (400.0, 200.0),
            (401.0, 436.0),
            (-1.0, 10.0),
            (800.0, 10.0),
            (400.0, 700.0),
        ] {
            assert!(!in_tab_rows(areas, x, y), "{x},{y}");
        }
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_lower_strip_inset_matches_main_row_beside_side_panels() {
        gtk4::init().expect("GTK display");
        crate::tabler_icons::init();
        // Register the real Chrome, hosts and assistant style providers in the same way as the
        // window does.
        let _chrome = chrome::Chrome::new();
        let _hosts = hosts_panel::HostsPanel::new();
        let _ai = ai_panel::AiPanel::new();

        fn pump(millis: u64) {
            let context = glib::MainContext::default();
            let until = Instant::now() + Duration::from_millis(millis);
            while Instant::now() < until {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            while context.pending() {
                context.iteration(false);
            }
        }

        let measure = |hosts_shown: bool, ai_shown: bool| -> ((f32, f32), (f32, f32)) {
            let window = gtk4::Window::new();
            window.set_default_size(600, 200);
            let outer = gtk4::Paned::new(gtk4::Orientation::Horizontal);
            if ai_shown {
                outer.add_css_class("ai-shown");
            }
            let body = gtk4::Paned::new(gtk4::Orientation::Horizontal);
            if hosts_shown {
                body.add_css_class("hosts-shown");
            }
            let container = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            container.set_size_request(400, 120);
            let main = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            main.add_css_class("session-strip");
            main.add_css_class("main-row");
            main.add_css_class("has-lower-row");
            main.set_hexpand(true);
            let lower = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            lower.add_css_class("session-strip");
            lower.add_css_class("lower-row");
            lower.set_hexpand(true);
            container.append(&main);
            container.append(&lower);
            body.set_end_child(Some(&container));
            outer.set_start_child(Some(&body));
            window.set_child(Some(&outer));
            window.present();
            pump(120);

            let width = container.width() as f32;
            assert!(width > 0.0, "the tab row container must be allocated");
            let insets = |row: &gtk4::Box, label: &str| -> (f32, f32) {
                let bounds = row
                    .compute_bounds(&container)
                    .unwrap_or_else(|| panic!("{label} row must have bounds"));
                let left = bounds.x();
                let right = width - (bounds.x() + bounds.width());
                (left, right)
            };
            let result = (insets(&main, "main"), insets(&lower, "lower"));
            window.close();
            result
        };

        let assert_insets = |found: (f32, f32), expected: (f32, f32), label: &str| {
            assert!(
                (found.0 - expected.0).abs() <= 0.5 && (found.1 - expected.1).abs() <= 0.5,
                "{label}: expected left/right insets {expected:?}, got {found:?}"
            );
        };

        // Closed: main 6/6, lower 18/18. With a panel open the main row keeps 2 px on the panel
        // side, so the lower row keeps its 12 px inset at 14 px on that side and 18 px on the
        // other.
        for (hosts_shown, ai_shown, main, lower) in [
            (false, false, (6.0, 6.0), (18.0, 18.0)),
            (true, false, (2.0, 6.0), (14.0, 18.0)),
            (false, true, (6.0, 2.0), (18.0, 14.0)),
            (true, true, (2.0, 2.0), (14.0, 14.0)),
        ] {
            let (found_main, found_lower) = measure(hosts_shown, ai_shown);
            let case = format!("hosts={hosts_shown} ai={ai_shown}");
            assert_insets(found_main, main, &format!("{case} main"));
            assert_insets(found_lower, lower, &format!("{case} lower"));
        }
    }

    #[test]
    fn split_hint_stays_below_the_new_groups_tab_row() {
        let area = layout::Rect {
            x: 10.0,
            y: 20.0,
            w: 800.0,
            h: 400.0,
        };
        let row = 44.0;
        let group = GroupArea {
            id: 0,
            area,
            panes: layout::Rect {
                x: 10.0,
                y: 64.0,
                w: 800.0,
                h: 356.0,
            },
        };
        let expected = [
            (
                layout::Side::Left,
                layout::Rect {
                    x: 10.0,
                    y: 64.0,
                    w: 400.0,
                    h: 356.0,
                },
            ),
            (
                layout::Side::Right,
                layout::Rect {
                    x: 410.0,
                    y: 64.0,
                    w: 400.0,
                    h: 356.0,
                },
            ),
            (
                layout::Side::Top,
                layout::Rect {
                    x: 10.0,
                    y: 64.0,
                    w: 800.0,
                    h: 156.0,
                },
            ),
            (
                layout::Side::Bottom,
                layout::Rect {
                    x: 10.0,
                    y: 264.0,
                    w: 800.0,
                    h: 156.0,
                },
            ),
        ];
        for (side, rect) in expected {
            let hint = split_hint_panes(area, side, row);
            assert_eq!(hint, rect, "{side:?}");
            assert!(
                hint.y >= group.panes.y && hint.y + hint.h <= group.panes.y + group.panes.h,
                "the preview must stay inside the group's panes: {hint:?}"
            );
            assert!(
                !in_tab_rows([group], hint.x + 1.0, hint.y),
                "the preview must not extend under a tab strip: {hint:?}"
            );
        }
    }

    #[test]
    fn ai_never_changes_shell_startup_options() {
        let mut settings = Settings::default();
        for enabled in [false, true, false] {
            settings.ai_assistant = enabled;
            let options = local_session_options(&settings);
            assert_eq!(options.shell, settings.resolved_command());
            assert_eq!(options.working_directory, settings.working_directory);
            assert!(options.env.is_empty());
        }
    }

    /// Opt-in integration regression: uses the selected binary's real startup settings and
    /// desktop theme. Run alone on the affected GTK desktop, never in the default test suite.
    #[test]
    #[ignore = "requires an explicit KORTERM_CSS_REGRESSION_BINARY and affected GTK desktop"]
    fn terminal_column_css_startup_survives_snapshot() {
        let binary = std::env::var_os("KORTERM_CSS_REGRESSION_BINARY")
            .expect("select the binary to test explicitly");
        assert!(std::env::var_os("DISPLAY").is_some(), "requires DISPLAY");
        let status = std::process::Command::new("timeout")
            .args([
                "--signal=TERM",
                "--kill-after=3s",
                "5s",
                "dbus-run-session",
                "--",
            ])
            .arg(binary)
            .status()
            .expect("launch isolated GTK startup regression");
        assert_eq!(
            status.code(),
            Some(124),
            "GTK startup must survive until the timeout, not exit or crash"
        );
    }

    /// A cheap session for tests that only need a `Tab` to exist, not run anything real.
    pub(super) fn test_session() -> Session {
        Session::spawn(SessionOptions {
            shell: Some(("/bin/sh".into(), vec!["-c".into(), "sleep 5".into()])),
            ..SessionOptions::default()
        })
        .expect("spawn a test session")
    }

    #[test]
    fn extended_palette_updates_existing_tab_before_inverse() {
        let session = Session::spawn(SessionOptions {
            shell: Some((
                "/bin/sh".into(),
                vec![
                    "-c".into(),
                    concat!(
                        r"printf '\033[38;5;21mA\033[7mB\033[0;38;2;1;2;3mC",
                        r"\033]4;244;rgb:11/22/33\007\033[38;5;244mD'; sleep 5"
                    )
                    .into(),
                ],
            )),
            ..SessionOptions::default()
        })
        .unwrap();
        let mut settings = Settings::default();
        let themes = korterm_render::Theme::builtin();
        let tab = Tab::new(0, session, 12.0);
        let mut palette = settings.resolved_palette(&themes).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let paint = snapshot(&tab.panes[0].session, &palette, false, None);
            if paint.cells[3].c == 'D' {
                assert_eq!(
                    paint.cells[0].fg,
                    to_f32(alacritty_terminal::vte::ansi::Rgb { r: 0, g: 0, b: 255 })
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "missing terminal output"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        settings.adapt_extended_colors = true;
        // Resolve colours before the snapshot applies inverse and selection.
        palette = settings.resolved_palette(&themes).unwrap();
        let paint = snapshot(&tab.panes[0].session, &palette, false, None);
        let blue_rgb = korterm_render::Theme::kornord_dark().ansi[12];
        let blue = to_f32(alacritty_terminal::vte::ansi::Rgb {
            r: blue_rgb.r,
            g: blue_rgb.g,
            b: blue_rgb.b,
        });
        assert_eq!(paint.cells[0].fg, blue);
        assert_eq!(paint.cells[1].bg, blue);
        assert_eq!(paint.cells[1].fg, to_f32(palette.background));
        assert_eq!(
            paint.cells[2].fg,
            to_f32(alacritty_terminal::vte::ansi::Rgb { r: 1, g: 2, b: 3 })
        );
        assert_eq!(
            paint.cells[3].fg,
            to_f32(alacritty_terminal::vte::ansi::Rgb {
                r: 0x11,
                g: 0x22,
                b: 0x33
            })
        );
    }

    #[test]
    fn resolved_palette_and_settings_cover_all_groups_and_stored_sessions() {
        let mut settings = Settings::default();
        // This headless test does not need GTK accelerator parsing.
        settings.shortcuts = shortcut::ACTIONS
            .iter()
            .map(|(_, name, _, _)| (name.to_string(), String::new()))
            .collect();
        let themes = Theme::builtin();
        let palette = settings.resolved_palette(&themes).unwrap();
        let mut terminal = test_terminal(&settings, &themes, palette);
        use alacritty_terminal::{term::color::Colors, vte::ansi::Color};
        for enabled in [true, false] {
            settings.adapt_extended_colors = enabled;
            terminal.palette = settings.resolved_palette(&themes).unwrap();
            assert_eq!(
                terminal
                    .palette
                    .resolve(Color::Indexed(21), &Colors::default()),
                if enabled {
                    let c = Theme::kornord_dark().ansi[12];
                    alacritty_terminal::vte::ansi::Rgb {
                        r: c.r,
                        g: c.g,
                        b: c.b,
                    }
                } else {
                    alacritty_terminal::vte::ansi::Rgb { r: 0, g: 0, b: 255 }
                }
            );
        }
        assert_eq!(terminal.all_group_tabs().len(), 4);
        terminal.switch_workspace(7);
        terminal.focus_group(1);
        assert_eq!(terminal.tabs[0].panes[0].points, 12.0);
    }

    fn test_terminal(settings: &Settings, themes: &[Theme], palette: Palette) -> Terminal {
        let make_tab = |id| Tab::new(id, test_session(), 12.0);
        let mut stored = Workspace::slot(7);
        stored.tabs = vec![make_tab(2)];
        stored.groups = vec![
            TabGroup {
                id: 0,
                ..Default::default()
            },
            TabGroup {
                id: 1,
                tabs: vec![make_tab(3)],
                active: 0,
            },
        ];
        Terminal {
            behavior: Behavior::from_settings(settings),
            bindings: shortcut::Bindings::from_settings(
                &settings.shortcuts,
                settings.pass_function_keys_to_terminal,
            ),
            tab_names: tab_title::Names::new(&settings.tab_title),
            cwd_polled: Instant::now(),
            settings: settings.clone(),
            themes: themes.to_vec(),
            font: settings.font.clone(),
            tabs: vec![make_tab(0)],
            next_tab_id: 4,
            tab_stacks: tab_stacks::StackStore::default(),
            active: 0,
            groups: vec![
                TabGroup {
                    id: 0,
                    ..Default::default()
                },
                TabGroup {
                    id: 1,
                    tabs: vec![make_tab(1)],
                    active: 0,
                },
            ],
            focus: 0,
            arrangement: layout::Node::leaf(0),
            next_group: 2,
            workspaces: vec![Workspace::slot(0), stored],
            session_names: Default::default(),
            recorded_sessions: Default::default(),
            current: 0,
            popup_open: false,
            pointer_at: None,
            session_options: SessionOptions::default(),
            palette,
            atlases: HashMap::new(),
            renderer: None,
            scale: 1.0,
            default_points: 12.0,
            viewport: [800.0, 600.0],
            blink_on: true,
            blink_started: Instant::now(),
            search: find::Search::default(),
            hovered_pane: None,
            group_hint: None,
            bar_pane: None,
            bar_alpha: 0.0,
            bar_fading: false,
            bar_hot: false,
            bar_dragging: Cell::new(false),
            divider_dragging: Cell::new(None),
            selection_drag: None,
            bar_motion_at: Instant::now(),
            trace_key: None,
            trace_wakeup: None,
        }
    }

    #[test]
    fn target_label_names_session_group_tab_and_pane_without_ids() {
        let mut terminal = headless_terminal();
        terminal.tabs[0].custom_title = Some("deploy".into());
        terminal.tabs.push(Tab::new(10, test_session(), 12.0));
        terminal
            .tab_stacks
            .create(vec![0, 10], "Servers".into(), "#88c0d0".into(), None);
        terminal
            .session_names
            .insert(terminal.current_id(), "Work".into());
        let label = terminal.target_label(0, 0).expect("tab and pane exist");
        assert_eq!(
            label,
            "Session Work · Group Servers · Tab 1: deploy · Pane 1"
        );
        assert!(terminal.target_label(0, 9).is_none());
        assert!(terminal.target_label(10, 5).is_none());
    }

    #[test]
    fn target_label_excludes_osc_title_and_sanitizes_user_names() {
        let mut terminal = headless_terminal();
        terminal.tabs[0].title = "SPOOFED\n\u{202e}rm -rf".into();
        assert_eq!(
            terminal.target_label(0, 0).expect("tab and pane exist"),
            "Session 1 · Tab 1 · Pane 1"
        );
        terminal.tabs[0].custom_title = Some("prod-\u{202e}db\nnext-line".into());
        terminal.session_names.insert(
            terminal.current_id(),
            "Work\u{061c}-\u{200b}\u{feff}host\u{2028}injected".into(),
        );
        terminal.tabs.push(Tab::new(10, test_session(), 12.0));
        terminal.tab_stacks.create(
            vec![0, 10],
            "Servers\u{202e}evil".into(),
            "#88c0d0".into(),
            None,
        );
        let label = terminal.target_label(0, 0).expect("tab and pane exist");
        assert_eq!(
            label,
            "Session Work-host · Group Serversevil · Tab 1: prod-db · Pane 1"
        );
        for bad in [
            "SPOOFED",
            "rm -rf",
            "next-line",
            "injected",
            "\u{202e}",
            "\u{061c}",
        ] {
            assert!(!label.contains(bad), "unexpected {bad:?} in {label:?}");
        }
    }

    pub(super) fn headless_terminal() -> Terminal {
        let mut settings = Settings::default();
        settings.shortcuts = shortcut::ACTIONS
            .iter()
            .map(|(_, name, _, _)| (name.to_string(), String::new()))
            .collect();
        let themes = Theme::builtin();
        let palette = settings.resolved_palette(&themes).unwrap();
        test_terminal(&settings, &themes, palette)
    }

    #[test]
    fn tab_index_at_visual_slot_resolves_stacks_to_last_active_and_bounds_checks() {
        let mut terminal = headless_terminal();
        terminal.tabs.push(Tab::new(10, test_session(), 12.0));
        terminal.tabs.push(Tab::new(11, test_session(), 12.0));
        terminal.tabs.push(Tab::new(12, test_session(), 12.0));
        let stack = terminal
            .tab_stacks
            .create(vec![10, 11], "Stack".into(), "#88c0d0".into(), None)
            .expect("stack created");
        assert!(terminal.tab_stacks.get(stack).is_some());
        terminal.tab_stacks.activate(11);

        assert_eq!(terminal.tab_index_at_visual_slot(0, 0), Some(0));
        assert_eq!(terminal.tab_index_at_visual_slot(0, 1), Some(2));
        assert_eq!(terminal.tab_index_at_visual_slot(0, 2), Some(3));
        assert_eq!(terminal.tab_index_at_visual_slot(0, 3), None);
        assert_eq!(terminal.tab_index_at_visual_slot(99, 0), None);
    }

    #[test]
    fn focus_pane_side_stays_in_active_tab_at_group_boundaries() {
        let mut terminal = headless_terminal();
        assert_eq!(
            terminal.focus_pane_side(layout::Side::Right),
            (false, false)
        );

        // Split tab in group 0 side-by-side: pane 0 (left) and pane 1 (right).
        assert!(terminal.tabs[0].layout.split(0, true, 1));
        terminal.tabs[0]
            .panes
            .push(Pane::new(1, test_session(), 12.0));
        assert_eq!(terminal.tabs[0].active_pane, 0);

        assert_eq!(terminal.focus_pane_side(layout::Side::Right), (true, false));
        assert_eq!(terminal.tabs[0].active_pane, 1);
        assert_eq!(
            terminal.focus_pane_side(layout::Side::Right),
            (false, false)
        );
        assert_eq!(terminal.focus_pane_side(layout::Side::Left), (true, false));
        assert_eq!(terminal.tabs[0].active_pane, 0);

        // Split arrangement side-by-side: group 0 (left) and group 1 (right).
        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        assert_eq!(terminal.focus_pane_side(layout::Side::Right), (true, false));
        assert_eq!(terminal.focus, 0);
        assert_eq!(terminal.tabs[0].active_pane, 1);

        // A neighboring group must not turn a tab edge into a pane target, even in zoom.
        for zoomed in [false, true] {
            terminal.tabs[0].zoomed = zoomed;
            assert_eq!(
                terminal.focus_pane_side(layout::Side::Right),
                (false, false)
            );
            assert_eq!((terminal.focus, terminal.active), (0, 0));
            assert_eq!(terminal.tabs[0].active_pane, 1);
            assert_eq!(terminal.tabs[0].zoomed, zoomed);
            assert_eq!(terminal.focus_pane_side(layout::Side::Left), (true, zoomed));
            assert_eq!(terminal.tabs[0].active_pane, 0);
            assert_eq!(terminal.focus_pane_side(layout::Side::Left), (false, false));
            assert_eq!(
                terminal.focus_pane_side(layout::Side::Right),
                (true, zoomed)
            );
        }
        terminal.focus_group(1);
        assert_eq!(terminal.focus_pane_side(layout::Side::Left), (false, false));
        assert_eq!(terminal.focus, 1);
        terminal.focus_group(0);

        // Vertical cross-group split: group 0 (top) and group 1 (bottom).
        terminal.arrangement = layout::Node::Split {
            vertical: false,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        assert_eq!(
            terminal.focus_pane_side(layout::Side::Bottom),
            (false, false)
        );
        assert_eq!(terminal.focus, 0);
        assert_eq!(terminal.tabs[0].active_pane, 1);
        assert!(terminal.tabs[0].zoomed);
        terminal.focus_group(1);
        assert_eq!(terminal.focus_pane_side(layout::Side::Top), (false, false));
        assert_eq!(terminal.focus, 1);
    }

    #[test]
    fn focus_group_side_jumps_between_groups_preserving_active_panes() {
        let mut terminal = headless_terminal();
        assert_eq!(
            terminal.focus_group_side(layout::Side::Right),
            (false, false)
        );

        // Group 0 has two side-by-side panes, active on pane 0 (left).
        assert!(terminal.tabs[0].layout.split(0, true, 1));
        terminal.tabs[0]
            .panes
            .push(Pane::new(1, test_session(), 12.0));
        terminal.tabs[0].active_pane = 0;

        // Group 1 has two panes, active on pane 1.
        assert!(terminal.groups[1].tabs[0].layout.split(0, false, 1));
        terminal.groups[1].tabs[0]
            .panes
            .push(Pane::new(1, test_session(), 12.0));
        terminal.groups[1].tabs[0].active_pane = 1;

        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };

        // Jumps straight to group 1 even though group 0 still has pane 1 to its right.
        assert_eq!(
            terminal.focus_group_side(layout::Side::Right),
            (true, false)
        );
        assert_eq!(terminal.focus, 1);
        assert_eq!(terminal.tabs[0].active_pane, 1);
        assert_eq!(
            terminal.focus_group_side(layout::Side::Right),
            (false, false)
        );
        assert_eq!(terminal.focus_group_side(layout::Side::Left), (true, false));
        assert_eq!(terminal.focus, 0);
        assert_eq!(terminal.tabs[0].active_pane, 0);

        // Vertical arrangement works the same way.
        terminal.arrangement = layout::Node::Split {
            vertical: false,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        assert_eq!(
            terminal.focus_group_side(layout::Side::Bottom),
            (true, false)
        );
        assert_eq!(terminal.focus, 1);
        assert_eq!(terminal.focus_group_side(layout::Side::Top), (true, false));
        assert_eq!(terminal.focus, 0);
    }

    fn two_split_groups() -> Terminal {
        let mut terminal = headless_terminal();
        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.35,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        terminal
    }

    pub(super) fn add_test_pane(tab: &mut Tab, id: usize) {
        assert!(tab.layout.split(0, true, id));
        tab.panes.push(Pane::new(id, test_session(), 12.0));
        tab.active_pane = id;
    }

    #[test]
    fn step_split_wraps_active_tab_leaves_in_both_directions_including_zoom() {
        let mut terminal = two_split_groups();
        let mut tab = Tab::new(99, test_session(), 12.0);
        add_test_pane(&mut tab, 7);
        add_test_pane(&mut tab, 3);
        terminal.tabs.push(tab);
        terminal.active = 1;
        add_test_pane(&mut terminal.groups[1].tabs[0], 9);
        terminal.groups[1].tabs[0].zoomed = true;
        let arrangement = terminal.arrangement.clone();
        let layout = terminal.tabs[1].layout.clone();
        assert_eq!(layout.leaves(), vec![0, 3, 7]);

        for zoomed in [false, true] {
            terminal.tabs[1].zoomed = zoomed;
            terminal.tabs[1].active_pane = 7;
            for (delta, expected) in [(1, 0), (1, 3), (1, 7), (-1, 3), (-1, 0), (-1, 7)] {
                assert_eq!(terminal.step_split(delta), (true, zoomed));
                assert_eq!((terminal.focus, terminal.active), (0, 1));
                assert_eq!(terminal.tabs[1].active_pane, expected);
                assert_eq!(terminal.tabs[1].zoomed, zoomed);
                assert_eq!(terminal.tabs[1].layout, layout);
                assert_eq!(terminal.tabs[0].active_pane, 0);
                assert!(!terminal.tabs[0].zoomed);
                let target = &terminal.groups[1].tabs[0];
                assert_eq!(target.active_pane, 9);
                assert!(target.zoomed);
            }
            assert_eq!(terminal.step_split(0), (false, false));
            assert_eq!(terminal.step_split(3), (false, false));
        }
        terminal.active = 0;
        assert_eq!(terminal.step_split(1), (false, false));
        assert_eq!(terminal.step_split(-1), (false, false));
        assert_eq!((terminal.focus, terminal.active), (0, 0));
        assert_eq!(terminal.arrangement, arrangement);
    }

    #[test]
    fn focus_group_side_preserves_target_active_tab_pane_and_independent_zoom() {
        let mut terminal = two_split_groups();
        add_test_pane(&mut terminal.tabs[0], 7);
        let mut target = Tab::new(99, test_session(), 12.0);
        add_test_pane(&mut target, 9);
        terminal.groups[1].tabs.push(target);
        terminal.groups[1].active = 1;
        let arrangement = terminal.arrangement.clone();

        for (source_zoom, target_zoom) in [(true, false), (false, true), (true, true)] {
            terminal.tabs[0].zoomed = source_zoom;
            terminal.groups[1].tabs[1].zoomed = target_zoom;
            assert_eq!(
                terminal.focus_group_side(layout::Side::Right),
                (true, source_zoom)
            );
            assert_eq!((terminal.focus, terminal.active), (1, 1));
            assert_eq!(terminal.tabs[1].id, 99);
            assert_eq!(terminal.tabs[1].active_pane, 9);
            assert_eq!(terminal.is_zoomed(), target_zoom);
            assert_eq!(
                terminal.focus_group_side(layout::Side::Right),
                (false, false)
            );
            assert_eq!(
                terminal.focus_group_side(layout::Side::Left),
                (true, target_zoom)
            );
            assert_eq!((terminal.focus, terminal.active), (0, 0));
            assert_eq!(terminal.tabs[0].active_pane, 7);
            assert_eq!(terminal.is_zoomed(), source_zoom);
            assert_eq!(terminal.groups[1].active, 1);
            assert_eq!(terminal.groups[1].tabs[1].active_pane, 9);
            assert_eq!(terminal.groups[1].tabs[1].zoomed, target_zoom);
            assert_eq!(terminal.arrangement, arrangement);
        }
    }

    #[test]
    fn split_groups_without_pane_splits_cannot_zoom() {
        let mut terminal = two_split_groups();
        assert_eq!(terminal.tabs[terminal.active].layout.leaves(), vec![0]);
        assert!(!terminal.can_zoom());
        terminal.toggle_zoom_focused();
        assert!(!terminal.is_zoomed());
        assert!(!terminal.toggle_zoom_at(1, 0));
        assert_eq!(terminal.focus, 0);
        for group in [0, 1] {
            assert_eq!(
                Terminal::tab_split(&terminal.tabs_ref(group).unwrap()[0]),
                chrome::TabSplit::None
            );
        }
        assert_eq!(terminal.step_split(1), (false, false));
        assert_eq!(terminal.step_split(-1), (false, false));
        assert_eq!(terminal.focus, 0);
        assert_eq!(terminal.group_areas().len(), 2);
    }

    #[test]
    fn crossing_split_groups_preserves_tab_local_zoom() {
        let mut terminal = headless_terminal();
        terminal.tabs.push(Tab::new(99, test_session(), 12.0));
        add_test_pane(&mut terminal.tabs[0], 1);
        terminal.tabs[0].active_pane = 0;
        terminal.toggle_zoom_focused();
        assert!(terminal.split_tab(0, 0, 0, layout::Side::Right));
        let source = terminal.focus;
        let arrangement = terminal.arrangement.clone();
        assert_eq!(terminal.focus_group_side(layout::Side::Left), (true, true));
        assert_eq!(terminal.focus, 0);
        assert!(!terminal.is_zoomed());
        assert!(terminal.tabs_ref(source).unwrap()[0].zoomed);
        assert_eq!(terminal.group_areas().len(), 2);
        terminal.toggle_zoom_focused();
        assert!(!terminal.is_zoomed());
        assert_eq!(
            terminal.focus_group_side(layout::Side::Right),
            (true, false)
        );
        assert!(terminal.is_zoomed());
        assert_eq!(terminal.arrangement, arrangement);
    }

    #[test]
    fn zoom_is_independent_in_two_groups_with_pane_splits() {
        let mut terminal = two_split_groups();
        add_test_pane(&mut terminal.tabs[0], 7);
        add_test_pane(&mut terminal.groups[1].tabs[0], 9);
        add_test_pane(&mut terminal.groups[1].tabs[0], 3);
        let arrangement = terminal.arrangement.clone();
        let layouts = [0, 1].map(|group| terminal.tabs_ref(group).unwrap()[0].layout.clone());
        let areas = terminal.group_areas();
        assert_eq!(
            Terminal::tab_split(&terminal.tabs[0]),
            chrome::TabSplit::Split {
                current: 2,
                total: 2
            }
        );
        assert_eq!(
            Terminal::tab_split(&terminal.groups[1].tabs[0]),
            chrome::TabSplit::Split {
                current: 2,
                total: 3
            }
        );
        terminal.toggle_zoom_focused();
        assert_eq!(terminal.focus_group_side(layout::Side::Right), (true, true));
        assert!(!terminal.is_zoomed());
        assert!(terminal.tabs_ref(0).unwrap()[0].zoomed);
        terminal.toggle_zoom_focused();
        for (group, area) in terminal.group_areas().iter().enumerate() {
            assert_eq!(area.area, areas[group].area);
            let tab = &terminal.tabs_ref(area.id).unwrap()[0];
            let (panes, dividers) = terminal.effective_pane_layout(area.id, 0, tab, area.panes);
            assert_eq!(panes, vec![(tab.active_pane, area.panes)]);
            assert!(dividers.is_empty());
            assert_eq!(tab.layout, layouts[group]);
        }
        // Group dividers span the window, not the focused group's pane area.
        let full = layout::Rect {
            x: 0.0,
            y: 0.0,
            w: terminal.viewport[0],
            h: terminal.viewport[1],
        };
        let (_, dividers) = terminal
            .arrangement
            .layout(full, terminal.behavior.divider_width);
        let divider = dividers[0].rect;
        assert!(group_divider_at(
            &terminal,
            divider.x + divider.w / 2.0,
            divider.y + divider.h / 2.0,
        )
        .is_some());
        assert_eq!(terminal.step_split(1), (true, true));
        assert!(terminal.is_zoomed());
        terminal.focus_group(0);
        terminal.tabs[0].active_pane = 7;
        assert_eq!(
            terminal.focus_pane_side(layout::Side::Right),
            (false, false)
        );
        assert_eq!(terminal.focus, 0);
        assert_eq!(terminal.focus_group_side(layout::Side::Right), (true, true));
        assert_eq!(terminal.focus, 1);
        assert!(terminal.tabs_ref(0).unwrap()[0].zoomed);
        assert!(terminal.is_zoomed());
        terminal.switch_workspace(7);
        terminal.switch_workspace(0);
        assert!(terminal.is_zoomed());
        terminal.toggle_zoom_focused();
        assert!(!terminal.is_zoomed());
        terminal.focus_group(0);
        assert!(terminal.is_zoomed());
        assert_eq!(terminal.arrangement, arrangement);
    }

    #[test]
    fn resolve_bound_target_rejects_hidden_panes_but_keeps_neighbor_groups() {
        let mut terminal = headless_terminal();
        terminal.viewport = [800.0, 600.0];
        let p0_id = terminal.tabs[0].panes[0].session.identity();
        let p1 = Pane::new(1, test_session(), 12.0);
        let p1_id = p1.session.identity();
        let tab0_id = terminal.tabs[0].id;
        assert!(terminal.tabs[0].layout.split(0, true, 1));
        terminal.tabs[0].panes.push(p1);
        terminal.tabs[0].active_pane = 0;

        let g1_tab_id = terminal.groups[1].tabs[0].id;
        let g1_p0_id = terminal.groups[1].tabs[0].panes[0].session.identity();

        let workspace = terminal.current_id();
        let bind = |tab_id, pane_id, identity| BoundPasteTarget {
            workspace,
            tab_id,
            pane_id,
            identity,
            pointer_targeted: true,
        };

        // Intra-tab pane zoom hides non-active pane 1.
        terminal.tabs[0].zoomed = true;
        assert!(terminal
            .resolve_bound_target(bind(tab0_id, 0, p0_id))
            .is_some());
        assert!(terminal
            .resolve_bound_target(bind(tab0_id, 1, p1_id))
            .is_none());
        terminal.tabs[0].zoomed = false;

        // Tab zoom hides pane 1, but the neighboring group remains a valid target.
        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        terminal.tabs[0].zoomed = true;
        assert!(terminal
            .resolve_bound_target(bind(tab0_id, 0, p0_id))
            .is_some());
        assert!(terminal
            .resolve_bound_target(bind(tab0_id, 1, p1_id))
            .is_none());
        assert!(terminal
            .resolve_bound_target(bind(g1_tab_id, 0, g1_p0_id))
            .is_some());
    }

    #[test]
    fn toggle_zoom_at_matches_displayed_state_and_guards_bounds() {
        let mut terminal = headless_terminal();
        terminal.viewport = [800.0, 600.0];
        add_test_pane(&mut terminal.tabs[0], 1);
        // Add a second multi-pane tab in group 0.
        let mut tab_b = Tab::new(99, test_session(), 12.0);
        assert!(tab_b.layout.split(0, true, 1));
        tab_b.panes.push(Pane::new(1, test_session(), 12.0));
        terminal.tabs.push(tab_b);
        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        terminal.tabs[0].zoomed = true;

        // Out-of-range indices on focused and unfocused groups are rejected without mutation.
        assert!(!terminal.toggle_zoom_at(0, 99));
        assert!(!terminal.toggle_zoom_at(1, 99));
        assert_eq!((terminal.focus, terminal.active), (0, 0));
        assert!(terminal.tabs[0].zoomed);

        // Inactive multi-pane tab B is not displayed as zoomed; clicking it switches to B and
        // toggles its own zoom on without changing the source tab.
        assert!(!terminal.is_tab_zoomed(0, 1));
        assert!(terminal.toggle_zoom_at(0, 1));
        assert_eq!((terminal.focus, terminal.active), (0, 1));
        assert!(terminal.is_zoomed());

        // Clicking an already-zoomed inactive tab switches to it and unzooms only that tab.
        assert!(terminal.tabs[0].zoomed);
        assert!(terminal.is_tab_zoomed(0, 0));
        assert!(terminal.toggle_zoom_at(0, 0));
        assert_eq!((terminal.focus, terminal.active), (0, 0));
        assert!(!terminal.is_zoomed());
        assert!(!terminal.tabs[0].zoomed);
        assert!(terminal.tabs[1].zoomed);
        assert!(!terminal.toggle_zoom_at(99, 0));
        assert!(!terminal.toggle_zoom_at(1, 0));
        assert_eq!((terminal.focus, terminal.active), (0, 0));
    }

    #[test]
    #[ignore = "requires GTK display on the test VM"]
    fn gtk_tab_local_zoom_keeps_neighbor_groups_and_independent_buttons() {
        use gtk4::prelude::*;

        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let app = gtk4::Application::builder()
            .application_id("org.korterm.test.tab_local_zoom")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>)
            .expect("register test application");

        let mut settings = Settings::default();
        settings.tray_icon = false;
        settings.confirm_close = false;
        settings.restore_tabs = false;
        settings.hide_single_tab_bar = false;
        settings.ssh_manager = false;
        settings.ai_assistant = false;
        settings.quick_commands = false;

        let themes = Theme::builtin().to_vec();
        let palette = settings.resolved_palette(&themes).expect("palette");
        let font = settings.font.clone();
        let behavior = Behavior::from_settings(&settings);
        let startup = Startup {
            active_profile: Rc::new(RefCell::new(profiles::ActiveProfile {
                target: profiles::ProfileTarget::Named(profiles::DEFAULT_PROFILE.into()),
                path: None,
                explicit_cli: true,
            })),
            behavior,
            font,
            palette,
            options: SessionOptions {
                shell: Some(("/bin/sh".into(), vec!["-c".into(), "sleep 5".into()])),
                ..SessionOptions::default()
            },
            settings,
            themes,
        };

        let (tx, _rx) = std::sync::mpsc::sync_channel(8);
        let tray_manager = Rc::new(tray::Manager::new(
            tx,
            "org.korterm.test.tab_local_zoom",
            "test",
        ));
        let windows: Windows = Rc::new(RefCell::new(Vec::new()));
        assert!(open_window(
            &app,
            &startup,
            &windows,
            tray_manager,
            false,
            false
        ));

        let ui = windows.borrow()[0].clone();
        fn zoom_buttons(root: &gtk4::Widget) -> Vec<gtk4::Button> {
            let mut buttons = Vec::new();
            if root.has_css_class("tab-zoom") {
                buttons.push(
                    root.clone()
                        .downcast::<gtk4::Button>()
                        .expect("zoom button"),
                );
            }
            let mut child = root.first_child();
            while let Some(widget) = child {
                buttons.extend(zoom_buttons(&widget));
                child = widget.next_sibling();
            }
            buttons
        }

        ui.new_tab();
        {
            let mut t = ui.terminal.borrow_mut();
            assert!(t.split_tab(0, 1, 0, layout::Side::Right));
            t.focus_group(0);
        }
        ui.refresh();
        let root: gtk4::Widget = ui.window.clone().upcast();
        assert!(zoom_buttons(&root).is_empty());
        ui.toggle_zoom();
        assert!(!ui.terminal.borrow().is_zoomed());
        assert!(!ui.can_perform(shortcut::Action::NextSplit));
        assert!(!ui.can_perform(shortcut::Action::PreviousSplit));
        ui.step_split(1);
        ui.step_split(-1);
        ui.focus_pane_side(layout::Side::Right);
        assert_eq!(ui.terminal.borrow().focus, 0);

        // The unmapped test window has no geometry; group and pane neighbors need a real one.
        ui.terminal.borrow_mut().viewport = [800.0, 600.0];
        ui.split(true);
        assert!(ui.can_perform(shortcut::Action::NextSplit));
        assert!(ui.can_perform(shortcut::Action::PreviousSplit));
        // Pane cycling stays inside this tab: the other group keeps one pane.
        let other_group = (0..2).find(|id| *id != ui.terminal.borrow().focus).unwrap();
        let other_panes = ui
            .terminal
            .borrow()
            .tabs_of(other_group)
            .map(|(tabs, _)| tabs.len());
        ui.step_split(1);
        assert_eq!(ui.terminal.borrow().focus, 0);
        assert_eq!(
            ui.terminal
                .borrow()
                .tabs_of(other_group)
                .map(|(tabs, _)| tabs.len()),
            other_panes
        );
        // The other group holds one pane, so pane cycling must be unavailable there.
        let first_group = ui.terminal.borrow().focus;
        let towards_other = {
            let t = ui.terminal.borrow();
            let pos = t
                .arrangement
                .leaves()
                .iter()
                .position(|&id| id == other_group)
                .unwrap();
            if pos == 0 {
                layout::Side::Left
            } else {
                layout::Side::Right
            }
        };
        let towards_first = if towards_other == layout::Side::Left {
            layout::Side::Right
        } else {
            layout::Side::Left
        };
        ui.focus_group_side(towards_other);
        assert_eq!(
            ui.terminal.borrow().focus,
            other_group,
            "the other group takes the focus"
        );
        assert!(!ui.can_perform(shortcut::Action::NextSplit));
        assert!(!ui.can_perform(shortcut::Action::PreviousSplit));
        // Give the other group a two-pane tab of its own so both can zoom independently.
        ui.new_tab();
        ui.split(true);
        ui.refresh();
        let buttons = zoom_buttons(&root);
        assert_eq!(buttons.len(), 2, "one zoom button per two-pane group");
        for button in &buttons {
            let tip = button.tooltip_text().unwrap();
            assert!(tip.contains("/2, Ctrl+Shift+Z"), "{tip}");
            assert!(!button.has_css_class("zoomed"));
        }
        // `refresh` builds the rows in `arrangement.leaves()` order, so the buttons follow it too.
        let mut buttons = zoom_buttons(&root);
        assert_eq!(buttons.len(), 2);
        let other_button = buttons.pop().unwrap();
        let first_button = buttons.pop().unwrap();
        first_button.emit_clicked();
        let buttons = zoom_buttons(&root);
        assert_eq!(
            buttons.iter().filter(|b| b.has_css_class("zoomed")).count(),
            1
        );
        let zoomed_groups = |t: &Terminal| -> Vec<bool> {
            t.arrangement
                .leaves()
                .into_iter()
                .map(|g| {
                    let (tabs, active) = t.tabs_of(g).unwrap();
                    tabs[active].zoomed
                })
                .collect()
        };
        // A button always zooms its own group's tab and moves the focus there.
        assert_eq!(
            zoomed_groups(&ui.terminal.borrow()),
            vec![true, false],
            "only the first group's tab is zoomed"
        );
        assert_eq!(ui.terminal.borrow().focus, first_group);
        // Leaving the zoomed group neither zooms the neighbour nor loses this tab's zoom.
        ui.focus_group_side(towards_other);
        assert!(!ui.terminal.borrow().is_zoomed());
        other_button.emit_clicked();
        assert!(zoom_buttons(&root)
            .iter()
            .all(|button| button.has_css_class("zoomed")));
        assert_eq!(zoomed_groups(&ui.terminal.borrow()), vec![true, true]);
        assert!(ui.terminal.borrow().is_zoomed());
        ui.focus_group_side(towards_first);
        assert!(ui.terminal.borrow().is_zoomed());
        let (first, last) = {
            let t = ui.terminal.borrow();
            let leaves = t.tabs[t.active].layout.leaves();
            (leaves[0], leaves[1])
        };
        let active_tab = ui.terminal.borrow().active;
        let pane_dir = |to_last: bool| {
            let t = ui.terminal.borrow();
            let tab = &t.tabs[t.active];
            let (panes, _) = tab.layout.layout(
                layout::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 800.0,
                    h: 600.0,
                },
                t.behavior.divider_width,
            );
            let target = if to_last { last } else { first };
            let me = if to_last { first } else { last };
            let rect = |id: usize| panes.iter().find(|(p, _)| *p == id).unwrap().1;
            let (a, b) = (rect(me), rect(target));
            if b.x > a.x {
                layout::Side::Right
            } else {
                layout::Side::Left
            }
        };
        // Pane navigation inside a zoomed tab cycles through the hidden panes and stays put.
        let before_cycle = ui.terminal.borrow().tabs[active_tab].active_pane;
        let expected_next = if before_cycle == first { last } else { first };
        assert_ne!(before_cycle, expected_next);
        ui.perform(shortcut::Action::NextSplit);
        {
            let t = ui.terminal.borrow();
            assert_eq!((t.focus, t.active), (first_group, active_tab));
            assert_eq!(t.tabs[t.active].active_pane, expected_next);
            assert!(t.is_zoomed());
        }
        ui.perform(shortcut::Action::PreviousSplit);
        {
            let t = ui.terminal.borrow();
            assert_eq!(t.tabs[t.active].active_pane, before_cycle);
            assert!(t.is_zoomed());
        }
        let to_first = pane_dir(false);
        ui.focus_pane_side(to_first);
        assert_eq!(ui.terminal.borrow().tabs[active_tab].active_pane, first);
        assert_eq!(ui.terminal.borrow().focus, first_group);
        // The other group is still visible beside the zoomed one, with its own single pane.
        ui.focus_group_side(towards_other);
        assert!(ui.terminal.borrow().is_zoomed());
        {
            let t = ui.terminal.borrow();
            assert_eq!(t.focus, other_group);
            assert!(t.tabs[t.active].zoomed);
            let areas = t.group_areas();
            assert_eq!(areas.len(), 2);
            for area in areas {
                assert!(area.area.w < t.viewport[0]);
                let (tabs, active) = t.tabs_of(area.id).unwrap();
                let tab = &tabs[active];
                let (panes, _) = t.effective_pane_layout(area.id, active, tab, area.panes);
                assert_eq!(panes, vec![(tab.active_pane, area.panes)]);
            }
        }
        zoom_buttons(&root)[0].emit_clicked();
        let buttons = zoom_buttons(&root);
        assert_eq!(
            buttons.iter().filter(|b| b.has_css_class("zoomed")).count(),
            1
        );

        ui.quitting.set(true);
        ui.window.close();
        while glib::MainContext::default().iteration(false) {}
    }

    #[test]
    fn pointer_cursor_name_covers_group_and_unfocused_pane_dividers() {
        let mut terminal = headless_terminal();
        terminal.viewport = [800.0, 600.0];
        terminal.scale = 1.0;
        terminal.tabs[0]
            .panes
            .push(Pane::new(1, test_session(), 12.0));
        assert!(terminal.tabs[0].layout.split(0, true, 1));
        terminal.groups[1].tabs[0]
            .panes
            .push(Pane::new(1, test_session(), 12.0));
        assert!(terminal.groups[1].tabs[0].layout.split(0, false, 1));
        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };

        let full = layout::Rect {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 600.0,
        };
        let (_, group_divs) = terminal
            .arrangement
            .layout(full, terminal.behavior.divider_width);
        let gd = group_divs[0].rect;
        // Vertical group divider shows col-resize even inside the top tab-row band.
        assert_eq!(
            pointer_cursor_name(&terminal, gd.x + gd.w * 0.5, 4.0, false, false),
            "col-resize"
        );
        // Away from the divider: default in tab-row band, text in pane body.
        assert_eq!(
            pointer_cursor_name(&terminal, 20.0, 4.0, false, false),
            "default"
        );
        assert_eq!(
            pointer_cursor_name(&terminal, 20.0, 200.0, false, false),
            "text"
        );

        // Pane divider inside the unfocused group (group 1) shows row-resize.
        let area1 = terminal
            .group_areas()
            .into_iter()
            .find(|a| a.id == 1)
            .expect("group 1 area");
        let (_, pane_divs1) = terminal.groups[1].tabs[0]
            .layout
            .layout(area1.panes, terminal.behavior.divider_width);
        let pd1 = pane_divs1[0].rect;
        assert_eq!(
            pointer_cursor_name(
                &terminal,
                pd1.x + pd1.w * 0.5,
                pd1.y + pd1.h * 0.5,
                false,
                false
            ),
            "row-resize"
        );

        // Horizontal group divider shows row-resize.
        terminal.arrangement = layout::Node::Split {
            vertical: false,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        let (_, hdivs) = terminal
            .arrangement
            .layout(full, terminal.behavior.divider_width);
        let hd = hdivs[0].rect;
        assert_eq!(
            pointer_cursor_name(
                &terminal,
                hd.x + hd.w * 0.5,
                hd.y + hd.h * 0.5,
                false,
                false
            ),
            "row-resize"
        );

        // While dragging a divider, its resize cursor stays locked regardless of pointer position.
        terminal.divider_dragging.set(Some(true));
        assert_eq!(
            pointer_cursor_name(&terminal, 20.0, 4.0, true, true),
            "col-resize"
        );
        terminal.divider_dragging.set(Some(false));
        assert_eq!(
            pointer_cursor_name(&terminal, 20.0, 4.0, true, true),
            "row-resize"
        );
    }

    #[test]
    fn drag_group_divider_clamps_to_tab_bars_and_updates_row_bounds() {
        let mut terminal = headless_terminal();
        terminal.viewport = [800.0, 600.0];
        terminal.scale = 1.0;
        terminal.settings.hide_single_tab_bar = false;
        // Expand group 0 into a two-row tab stack to exercise unequal tab-bar heights.
        terminal.tabs.push(Tab::new(10, test_session(), 12.0));
        terminal
            .tab_stacks
            .create(vec![0, 10], "Stack".into(), "#88c0d0".into(), None);

        // Horizontal split: group 0 (top, two rows) and group 1 (bottom, one row).
        terminal.arrangement = layout::Node::Split {
            vertical: false,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        let row0 = terminal.group_row_space(0);
        let row1 = terminal.group_row_space(1);
        assert!(row0 > row1);

        drag_group_divider(&mut terminal, 0, 400.0, 0.0);
        let areas = terminal.group_areas();
        let a0 = areas.iter().find(|a| a.id == 0).unwrap();
        assert!(a0.area.h >= row0, "a0.h={} < row0={row0}", a0.area.h);
        let bounds = terminal.row_bounds();
        assert!(bounds.iter().any(|b| b.group == 0 && b.level.is_none()));
        assert!(bounds.iter().any(|b| b.group == 0 && b.level.is_some()));
        assert!(bounds.iter().any(|b| b.group == 1 && b.level.is_none()));

        drag_group_divider(&mut terminal, 0, 400.0, 600.0);
        let areas = terminal.group_areas();
        let a1 = areas.iter().find(|a| a.id == 1).unwrap();
        assert!(a1.area.h >= row1, "a1.h={} < row1={row1}", a1.area.h);
        let bounds = terminal.row_bounds();
        let b1 = bounds
            .iter()
            .find(|b| b.group == 1 && b.level.is_none())
            .unwrap();
        assert!(
            (b1.y - f64::from(a1.area.y)).abs() < 1e-3,
            "row y={} must track group y={}",
            b1.y,
            a1.area.y
        );

        // Vertical split: neither group shrinks below minimum width, and row bounds track x/width.
        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        let min_w = (MIN_GROUP_WIDTH_PREF * settings::interface_scale_factor().max(1.0)).round();
        drag_group_divider(&mut terminal, 0, 0.0, 200.0);
        let areas = terminal.group_areas();
        let a0 = areas.iter().find(|a| a.id == 0).unwrap();
        let a1 = areas.iter().find(|a| a.id == 1).unwrap();
        assert!(a0.area.w >= min_w - 1e-2, "a0.w={} < {min_w}", a0.area.w);
        let bounds = terminal.row_bounds();
        let b0 = bounds
            .iter()
            .find(|b| b.group == 0 && b.level.is_none())
            .unwrap();
        let b1 = bounds
            .iter()
            .find(|b| b.group == 1 && b.level.is_none())
            .unwrap();
        assert!((b0.width - f64::from(a0.area.w)).abs() < 1e-3);
        assert!((b1.x - f64::from(a1.area.x)).abs() < 1e-3);
        assert!((b1.width - f64::from(a1.area.w)).abs() < 1e-3);
    }

    #[test]
    fn bound_paste_target_verifies_workspace_visibility_focus_and_session_identity() {
        let mut terminal = headless_terminal();
        terminal.tabs.push(Tab::new(10, test_session(), 12.0));
        let replay =
            Session::replay_events(SessionOptions::default(), Vec::new()).expect("replay session");
        terminal.tabs.push(Tab::new(11, replay, 12.0));

        // Focused paste target rejects focus/tab/workspace/exit changes.
        let focused = terminal.bind_paste_target(None).expect("focused live pane");
        assert_eq!(
            terminal
                .resolve_bound_paste(focused)
                .map(|p| p.session.identity()),
            Some(focused.identity)
        );
        terminal.active = 1;
        assert!(terminal.resolve_bound_paste(focused).is_none());
        terminal.active = 0;
        assert!(terminal.resolve_bound_paste(focused).is_some());

        // Switching workspace invalidates even a pointer-targeted binding from the old workspace.
        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        let pointer_bound = terminal
            .bind_paste_target(Some(PasteTarget {
                group: 1,
                tab: 0,
                pane: 0,
            }))
            .expect("group 1 live pane");
        assert!(terminal.resolve_bound_paste(pointer_bound).is_some());

        // Add another tab to group 1 and switch group 1 away from the bound tab: hidden tab is rejected.
        terminal.groups[1]
            .tabs
            .push(Tab::new(12, test_session(), 12.0));
        terminal.groups[1].active = 1;
        assert!(terminal.resolve_bound_paste(pointer_bound).is_none());
        terminal.groups[1].active = 0;
        assert!(terminal.resolve_bound_paste(pointer_bound).is_some());

        // Switching workspace rejects; switching back restores; exiting rejects.
        terminal.switch_workspace(7);
        assert!(terminal.resolve_bound_paste(pointer_bound).is_none());
        terminal.switch_workspace(0);
        assert!(terminal.resolve_bound_paste(pointer_bound).is_some());

        terminal.tabs[0].panes[0].exited = Some(0);
        assert!(terminal.resolve_bound_paste(focused).is_none());

        // Replay tab cannot be bound for paste.
        terminal.active = 2;
        assert!(terminal.bind_paste_target(None).is_none());
    }

    #[test]
    fn quick_target_detail_never_uses_untrusted_osc_title_and_strips_bidi() {
        let mut terminal = headless_terminal();
        terminal.tabs[0].title = "SPOOFED\n\u{202e}rm -rf".into();
        terminal.tabs[0].custom_title = Some("prod-\u{202e}db\nnext-line".into());
        let detail = format_quick_target_detail(&terminal, terminal.focused_pane());
        assert!(!detail.contains("SPOOFED"));
        assert!(!detail.contains("rm -rf"));
        assert!(!detail.contains('\u{202e}'));
        assert!(!detail.contains("next-line"));
        assert!(detail.contains("prod-db"));
        assert!(detail.contains(&terminal.focused_pane().session.identity().to_string()));
    }

    #[test]
    fn bound_delivery_distinguishes_switched_target_from_closed_session_and_keeps_metadata_safe() {
        let mut terminal = headless_terminal();
        terminal.tabs[0].title = "FAKE_OSC_TITLE\n\u{202e}evil".into();
        terminal.tabs[0].custom_title =
            Some("prod\u{061c}-\u{200b}\u{feff}host\u{2028}injected".into());
        let focused = terminal.bind_paste_target(None).expect("focused pane");
        assert!(terminal.has_live_session(focused.identity));
        let detail = format_bound_target_detail(&terminal, focused).expect("target detail");
        assert!(detail.contains("prod-host"));
        assert!(!detail.contains("injected"));
        assert!(!detail.contains("FAKE_OSC_TITLE"));

        // Fail closed when multi-line paste confirmation is enabled but no parent window exists.
        terminal.settings.paste_confirm = true;
        let gen_before = terminal.tabs[0].panes[0].session.input_generation();
        let shared = Rc::new(RefCell::new(terminal));
        let area_weak = glib::WeakRef::new();
        deliver_paste(
            &shared,
            None,
            area_weak,
            "echo line1\necho line2".into(),
            focused,
        );
        assert_eq!(
            shared.borrow().tabs[0].panes[0].session.input_generation(),
            gen_before
        );
        let mut terminal = Rc::try_unwrap(shared).ok().expect("unique").into_inner();

        // Switching to another tab keeps the session live, so failure instructs to switch back.
        terminal.tabs.push(Tab::new(10, test_session(), 12.0));
        terminal.active = 1;
        assert!(terminal.has_live_session(focused.identity));
        let err = try_write_paste_to_bound(&terminal, "echo ok", focused).unwrap_err();
        assert_eq!(err, target_mismatch_message(&terminal, focused.identity));

        // Moving into another workspace still sees the live session in workspace storage.
        terminal.switch_workspace(3);
        assert!(terminal.has_live_session(focused.identity));
        let err_ws = try_write_paste_to_bound(&terminal, "echo ok", focused).unwrap_err();
        assert_eq!(err_ws, err);

        // Exiting the bound session in the background workspace causes `has_live_session` to return false.
        terminal.switch_workspace(0);
        terminal.tabs[0].panes[0].exited = Some(0);
        assert!(!terminal.has_live_session(focused.identity));
        let closed_err = try_write_paste_to_bound(&terminal, "echo ok", focused).unwrap_err();
        assert_ne!(closed_err, err);

        // Pointer-targeted split group metadata resolves cleanly without exposing OSC titles.
        terminal.groups[1].tabs[0].title = "SPOOF_GROUP_OSC".into();
        terminal.groups[1].tabs[0].ssh_alias = Some("db-eu".into());
        terminal.arrangement = layout::Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(layout::Node::leaf(0)),
            second: Box::new(layout::Node::leaf(1)),
        };
        let split_bound = terminal
            .bind_paste_target(Some(PasteTarget {
                group: 1,
                tab: 0,
                pane: 0,
            }))
            .expect("split pane");
        let split_detail =
            format_bound_target_detail(&terminal, split_bound).expect("split detail");
        assert!(split_detail.contains("db-eu"));
        assert!(!split_detail.contains("SPOOF_GROUP_OSC"));
    }

    #[test]
    fn points_become_pixels_at_96_dpi_and_scale_with_the_window() {
        assert!((font_pixels(12.0, 1.0) - 16.0).abs() < 1e-4);
        assert!((font_pixels(12.0, 2.0) - 32.0).abs() < 1e-4);
    }

    #[test]
    fn scrollbar_render_coordinates_do_not_repeat_pane_offsets() {
        for scale in [1.0, 2.0] {
            for (x, y) in [(0.0, 40.0), (320.0, 240.0)] {
                let pane = layout::Rect {
                    x: x * scale,
                    y: y * scale,
                    w: 300.0 * scale,
                    h: 400.0 * scale,
                };
                let bar = Scrollbar {
                    strip: layout::Rect {
                        x: pane.x + 286.0 * scale,
                        y: pane.y,
                        w: 12.0 * scale,
                        h: pane.h,
                    },
                    thumb: layout::Rect {
                        x: pane.x + 290.0 * scale,
                        y: pane.y + 4.0 * scale,
                        w: 4.0 * scale,
                        h: 100.0 * scale,
                    },
                    offset: 100,
                    track_top: pane.y + 4.0 * scale,
                    track_h: 392.0 * scale,
                    history: 100,
                };
                let local = bar.relative_to(pane);
                assert_eq!(local.strip.x, 286.0 * scale);
                assert_eq!(local.strip.y, 0.0);
                assert_eq!(local.thumb.x, 290.0 * scale);
                assert_eq!(local.thumb.y, 4.0 * scale);
                assert_eq!(local.track_top, 4.0 * scale);
                assert_eq!(local.track_h, bar.track_h);
                assert_eq!(local.thumb.h, bar.thumb.h);
                assert_eq!(local.offset_for_top(local.thumb.y), 100);
                assert_eq!(bar.thumb.y, pane.y + 4.0 * scale);
            }
        }
    }

    #[test]
    fn scrollbar_thumb_top_maps_to_scroll_position() {
        let bar = Scrollbar {
            strip: layout::Rect {
                x: 0.0,
                y: 0.0,
                w: 12.0,
                h: 100.0,
            },
            thumb: layout::Rect {
                x: 3.0,
                y: 0.0,
                w: 6.0,
                h: 20.0,
            },
            offset: 0,
            track_top: 0.0,
            track_h: 100.0,
            history: 100,
        };
        // Thumb top at the track top is the oldest history; bottom is the live screen.
        assert_eq!(bar.offset_for_top(0.0), 100);
        assert_eq!(bar.offset_for_top(80.0), 0);
        // Thumb halfway along its travel maps to half the history.
        assert_eq!(bar.offset_for_top(40.0), 50);
        // Out-of-track pointers clamp to the ends.
        assert_eq!(bar.offset_for_top(-50.0), 100);
        assert_eq!(bar.offset_for_top(390.0), 0);
    }

    #[test]
    fn toggle_requires_an_existing_window() {
        assert!(!should_toggle(true, false));
        assert!(!should_toggle(false, true));
        assert!(should_toggle(true, true));
    }

    #[test]
    fn command_line_flags_are_found_in_forwarded_arguments() {
        let arguments = vec!["korterm".into(), "--toggle".into()];
        assert!(has_cli_flag(&arguments, "toggle"));
        assert!(!has_cli_flag(&arguments, "hidden"));
    }

    #[test]
    fn hidden_start_requires_a_working_tray() {
        assert!(!should_start_hidden(true, false));
        assert!(!should_start_hidden(false, true));
        assert!(should_start_hidden(true, true));
    }

    #[test]
    fn exit_confirmation_triggers_for_multiple_sessions_or_active_ssh() {
        assert!(!should_confirm_exit(true, 1, false));
        assert!(should_confirm_exit(true, 1, true));
        assert!(should_confirm_exit(true, 2, false));
        assert!(should_confirm_exit(true, 2, true));
        assert!(!should_confirm_exit(false, 2, false));
        assert!(!should_confirm_exit(false, 1, true));
    }

    #[test]
    fn a_failed_ssh_connection_holds_its_tab_open() {
        assert!(holds_open_on_exit(true, 0, 1));
        assert!(holds_open_on_exit(true, 0, 255));
    }

    #[test]
    fn a_clean_exit_does_not_hold_the_tab_open() {
        assert!(!holds_open_on_exit(true, 0, 0));
    }

    #[test]
    fn a_plain_shell_does_not_hold_its_tab_open() {
        assert!(!holds_open_on_exit(false, 0, 1));
    }

    #[test]
    fn a_split_pane_other_than_the_first_does_not_hold_open() {
        // ssh_pinned follows the tab's first pane; a local shell in a split pane exiting badly
        // is not a connection failure.
        assert!(!holds_open_on_exit(true, 1, 1));
    }

    #[test]
    fn poll_tab_directories_keeps_ssh_pinned_until_pane_zero_is_removed() {
        let terminal = RefCell::new(headless_terminal());
        {
            let mut t = terminal.borrow_mut();
            t.tabs[0].ssh_pinned = true;
            t.tabs[0].ssh = Some("alice@example.com".into());
            t.tabs[0].ssh_host = Some(korterm_ssh::Host {
                name: "box".into(),
                host: "example.com".into(),
                ..korterm_ssh::Host::default()
            });
            t.cwd_polled = Instant::now() - CWD_POLL - Duration::from_secs(1);
        }
        // Even while the test session has no foreground ssh (startup/exit race), pane 0 stays pinned.
        poll_tab_directories(&terminal);
        {
            let mut t = terminal.borrow_mut();
            assert!(t.tabs[0].ssh_pinned);
            assert_eq!(t.tabs[0].ssh.as_deref(), Some("alice@example.com"));
            assert!(t.tabs[0].ssh_host.is_some());
            t.tabs[0].panes[0].exited = Some(255);
            t.cwd_polled = Instant::now() - CWD_POLL - Duration::from_secs(1);
        }
        poll_tab_directories(&terminal);
        {
            let mut t = terminal.borrow_mut();
            assert!(t.tabs[0].ssh_pinned);
            assert_eq!(t.tabs[0].ssh.as_deref(), Some("alice@example.com"));
            assert!(t.tabs[0].ssh_host.is_some());
            assert!(holds_open_on_exit(t.tabs[0].ssh_pinned, 0, 255));
            t.tabs[0].panes = vec![Pane::new(1, test_session(), 12.0)];
            t.cwd_polled = Instant::now() - CWD_POLL - Duration::from_secs(1);
        }
        poll_tab_directories(&terminal);
        let t = terminal.borrow();
        assert!(!t.tabs[0].ssh_pinned);
        assert_eq!(t.tabs[0].ssh, None);
        assert_eq!(t.tabs[0].ssh_host, None);
    }

    #[test]
    fn ssh_window_titles_do_not_reuse_local_or_previous_connection_titles() {
        let mut pane = Pane::new(0, test_session(), 12.0);
        pane.reported_title = Some("local: ~/src".into());
        assert_eq!(pane.ssh_window_title(100, "user@remote"), "user@remote");
        pane.reported_ssh = Some(100);
        pane.reported_title = Some("remote: /srv/app".into());
        assert_eq!(
            pane.ssh_window_title(100, "user@remote"),
            "remote: /srv/app"
        );
        assert_eq!(pane.ssh_window_title(101, "user@remote"), "user@remote");
        pane.reported_title = None;
        assert_eq!(pane.ssh_window_title(100, "user@remote"), "user@remote");
    }

    #[test]
    fn ssh_exit_restores_local_tab_title_without_a_new_title_report() {
        let mut tab = Tab::new(0, test_session(), 12.0);
        assert!(tab.report_title(0, Some("local project".into())));
        tab.panes[0].report_title(Some("remote project".into()), Some(100));
        tab.title = "remote project".into();
        assert!(tab.restore_local_title());
        assert_eq!(tab.title, "local project");
        assert_eq!(
            tab.panes[0].reported_title.as_deref(),
            Some("local project")
        );
        assert!(!tab.restore_local_title());

        tab.panes[0].report_title(None, Some(101));
        tab.title = tab_title::local_identity();
        assert!(tab.restore_local_title());
        assert_eq!(tab.title, "local project");
    }

    #[test]
    fn pane_titles_survive_inactive_updates_and_same_shared_title() {
        let mut tab = Tab::new(0, test_session(), 12.0);
        tab.panes.push(Pane::new(1, test_session(), 12.0));
        assert!(tab.report_title(0, Some("A".into())));
        assert!(!tab.report_title(1, Some("B".into())));
        assert_eq!(tab.title, "A");
        assert_eq!(tab.panes[1].reported_title.as_deref(), Some("B"));
        tab.active_pane = 1;
        assert!(tab.report_title(1, Some("A".into())));
        assert_eq!(tab.panes[1].reported_title.as_deref(), Some("A"));
        assert!(!tab.report_title(1, Some("A".into())));
        assert!(tab.report_title(1, None));
        assert!(tab.panes[1].reported_title.is_none());
        assert_eq!(tab.panes[0].reported_title.as_deref(), Some("A"));
        assert!(!tab.report_title(99, Some("missing".into())));
    }

    #[test]
    fn an_exited_panes_tab_title_shows_its_exit_code() {
        let names = tab_title::Names::new("");
        let mut tab = Tab::new(0, test_session(), 12.0);
        assert!(!tab.display_title(&names).contains("exited"));
        tab.panes[0].exited = Some(255);
        assert_eq!(
            tab.display_title(&names),
            format!(
                "{} — connection ended (exit 255)",
                tab_title::local_identity()
            )
        );
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_ended_bar_close_tab_removes_ended_tab_and_refreshes_ui() {
        use gtk4::prelude::*;

        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let app = gtk4::Application::builder()
            .application_id("org.korterm.test.ended_bar")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>)
            .expect("register test application");

        let mut settings = Settings::default();
        settings.tray_icon = false;
        settings.confirm_close = false;
        settings.restore_tabs = false;
        settings.hide_single_tab_bar = false;
        settings.ssh_manager = false;
        settings.ai_assistant = false;
        settings.quick_commands = false;

        let themes = Theme::builtin().to_vec();
        let palette = settings.resolved_palette(&themes).expect("palette");
        let font = settings.font.clone();
        let behavior = Behavior::from_settings(&settings);
        let startup = Startup {
            active_profile: Rc::new(RefCell::new(profiles::ActiveProfile {
                target: profiles::ProfileTarget::Named(profiles::DEFAULT_PROFILE.into()),
                path: None,
                explicit_cli: true,
            })),
            behavior,
            font,
            palette,
            options: SessionOptions {
                shell: Some(("/bin/sh".into(), vec!["-c".into(), "sleep 5".into()])),
                ..SessionOptions::default()
            },
            settings,
            themes,
        };

        let (tx, _rx) = std::sync::mpsc::sync_channel(8);
        let tray_manager = Rc::new(tray::Manager::new(tx, "org.korterm.test.ended_bar", "test"));
        let windows: Windows = Rc::new(RefCell::new(Vec::new()));
        assert!(open_window(
            &app,
            &startup,
            &windows,
            tray_manager,
            false,
            false
        ));

        let ui = windows.borrow()[0].clone();
        ui.new_tab();
        {
            let mut t = ui.terminal.borrow_mut();
            let active = t.active;
            t.tabs[active].ssh_pinned = true;
            t.tabs[active].panes[0].exited = Some(130);
        }
        ui.refresh();

        let pump = |ms: u64| {
            let until = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        pump(120);

        assert!(ui.ended_bar.is_visible());

        fn collect_widgets(
            root: &gtk4::Widget,
            pred: &impl Fn(&gtk4::Widget) -> bool,
        ) -> Vec<gtk4::Widget> {
            let mut out = Vec::new();
            fn walk(
                w: &gtk4::Widget,
                pred: &impl Fn(&gtk4::Widget) -> bool,
                out: &mut Vec<gtk4::Widget>,
            ) {
                if pred(w) {
                    out.push(w.clone());
                }
                let mut child = w.first_child();
                while let Some(c) = child {
                    walk(&c, pred, out);
                    child = c.next_sibling();
                }
            }
            walk(root, pred, &mut out);
            out
        }

        let tab_buttons_before = collect_widgets(ui.chrome.rows_layer.upcast_ref(), &|w| {
            w.has_css_class("session-tab")
        });
        assert_eq!(
            tab_buttons_before.len(),
            2,
            "expected 2 tab buttons before close"
        );

        let close_label = i18n::text("Close tab", "Закрыть вкладку");
        let close_btn = collect_widgets(ui.ended_bar.upcast_ref(), &|w| {
            w.downcast_ref::<gtk4::Button>()
                .and_then(|b| b.label())
                .is_some_and(|text| text == close_label)
        })
        .into_iter()
        .next()
        .and_then(|w| w.downcast::<gtk4::Button>().ok())
        .expect("Close tab button in ended_bar");

        let center = close_btn
            .compute_point(
                &ui.window,
                &gtk4::graphene::Point::new(
                    close_btn.width() as f32 / 2.0,
                    close_btn.height() as f32 / 2.0,
                ),
            )
            .expect("mapped Close tab button point");
        let picked = ui.window.pick(
            center.x() as f64,
            center.y() as f64,
            gtk4::PickFlags::DEFAULT,
        );
        let hits_close_btn = picked.as_ref().is_some_and(|w| {
            w == close_btn.upcast_ref::<gtk4::Widget>()
                || w.is_ancestor(close_btn.upcast_ref::<gtk4::Widget>())
        });
        assert!(
            hits_close_btn,
            "expected pointer pick at Close tab button center to hit the button, got {picked:?}"
        );

        close_btn.emit_clicked();
        pump(60);

        assert_eq!(
            ui.terminal.borrow().tabs.len(),
            1,
            "ended tab must be removed after clicking Close tab"
        );
        assert!(
            !ui.ended_bar.is_visible(),
            "ended_bar must hide after closing the ended tab"
        );
        let tab_buttons_after = collect_widgets(ui.chrome.rows_layer.upcast_ref(), &|w| {
            w.has_css_class("session-tab")
        });
        assert_eq!(
            tab_buttons_after.len(),
            1,
            "tab bar must refresh to 1 tab after clicking Close tab"
        );

        // Split tab: pointer focus between live and ended panes syncs ended_bar, and Close closes
        // only the ended pane while keeping the live sibling pane.
        ui.split(true);
        let (ended_pane_id, live_pane_id) = {
            let mut t = ui.terminal.borrow_mut();
            let tab = &mut t.tabs[0];
            assert_eq!(tab.panes.len(), 2);
            let ended_id = tab.panes[0].id;
            let live_id = tab.panes[1].id;
            tab.ssh_pinned = true;
            tab.panes[0].exited = Some(130);
            tab.active_pane = ended_id;
            (ended_id, live_id)
        };
        ui.refresh();
        pump(40);
        assert!(ui.ended_bar.is_visible());

        ui.terminal.borrow_mut().tabs[0].active_pane = live_pane_id;
        ui.refresh_rows();
        assert!(!ui.ended_bar.is_visible());

        ui.terminal.borrow_mut().tabs[0].active_pane = ended_pane_id;
        ui.refresh_rows();
        assert!(ui.ended_bar.is_visible());

        close_btn.emit_clicked();
        pump(40);
        assert!(!ui.quitting.get());
        assert_eq!(ui.terminal.borrow().tabs.len(), 1);
        assert_eq!(ui.terminal.borrow().tabs[0].panes.len(), 1);
        assert_eq!(ui.terminal.borrow().tabs[0].panes[0].id, live_pane_id);
        assert!(!ui.ended_bar.is_visible());

        // Closing the final ended tab closes/quits cleanly without hanging.
        {
            let mut t = ui.terminal.borrow_mut();
            t.tabs[0].ssh_pinned = true;
            t.tabs[0].panes[0].exited = Some(130);
        }
        ui.refresh();
        pump(40);
        assert!(ui.ended_bar.is_visible());
        close_btn.emit_clicked();
        pump(40);
        assert!(ui.quitting.get());
    }

    fn with_function_key_window(
        run: impl FnOnce(&Rc<Ui>, &gtk4::EventControllerKey, &dyn Fn(u64)),
    ) {
        use gtk4::prelude::*;

        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let app = gtk4::Application::builder()
            .application_id("org.korterm.test.fkeys")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>)
            .expect("register test application");

        let mut settings = Settings::default();
        settings.tray_icon = false;
        settings.confirm_close = false;
        settings.restore_tabs = false;
        settings.ssh_manager = false;
        settings.ai_assistant = false;
        settings.quick_commands = false;

        let themes = Theme::builtin().to_vec();
        let palette = settings.resolved_palette(&themes).expect("palette");
        let font = settings.font.clone();
        let behavior = Behavior::from_settings(&settings);
        let startup = Startup {
            active_profile: Rc::new(RefCell::new(profiles::ActiveProfile {
                target: profiles::ProfileTarget::Named(profiles::DEFAULT_PROFILE.into()),
                path: None,
                explicit_cli: true,
            })),
            behavior,
            font,
            palette,
            options: SessionOptions {
                // `cat -v` shows every byte it reads as visible text, so the escape sequences the
                // keys become can be read back from the screen.
                shell: Some((
                    "/bin/sh".into(),
                    vec!["-c".into(), "stty raw -echo; exec cat -v".into()],
                )),
                ..SessionOptions::default()
            },
            settings,
            themes,
        };

        let (tx, _rx) = std::sync::mpsc::sync_channel(8);
        let tray_manager = Rc::new(tray::Manager::new(tx, "org.korterm.test.fkeys", "test"));
        let windows: Windows = Rc::new(RefCell::new(Vec::new()));
        assert!(open_window(
            &app,
            &startup,
            &windows,
            tray_manager,
            false,
            false
        ));

        let ui = windows.borrow()[0].clone();
        let pump = |ms: u64| {
            let until = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        pump(300);
        // The window's own focus widget, whatever window the manager has active.
        assert_eq!(
            gtk4::prelude::GtkWindowExt::focus(&ui.window).as_ref(),
            Some(ui.area.upcast_ref::<gtk4::Widget>()),
            "terminal starts focused"
        );

        // Named in `open_window`: the window has other capture-phase key controllers.
        let controllers = ui.window.observe_controllers();
        let function_keys = (0..controllers.n_items())
            .filter_map(|index| {
                controllers
                    .item(index)?
                    .downcast::<gtk4::EventControllerKey>()
                    .ok()
            })
            .find(|controller| controller.name().as_deref() == Some("function-keys"))
            .expect("the function-key controller on the main window");
        assert_eq!(
            function_keys.propagation_phase(),
            gtk4::PropagationPhase::Capture
        );

        run(&ui, &function_keys, &pump);
        ui.window.close();
        pump(60);
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_function_keys_reach_the_shell_ahead_of_gtk_bindings() {
        with_function_key_window(|ui, function_keys, pump| {
            let empty = gdk::ModifierType::empty();
            let shift = gdk::ModifierType::SHIFT_MASK;
            // The keys GTK's own widgets would otherwise take in the capture phase: `GtkPaned` binds
            // F6 and F8 for its handle, and the window binds F10 for its default widget.
            for (key, state) in [
                (gdk::Key::F6, empty),
                (gdk::Key::F8, empty),
                (gdk::Key::F10, empty),
                (gdk::Key::F6, shift),
                (gdk::Key::F8, shift),
                (gdk::Key::F10, shift),
                (gdk::Key::F5, empty),
            ] {
                assert!(
                    function_keys.emit_by_name::<bool>("key-pressed", &[&key, &0_u32, &state]),
                    "{key:?} must be taken for the terminal"
                );
            }
            // Every other key is left to the bubble-phase controller and the focused widget.
            let (key, code) = (gdk::Key::a, 0_u32);
            assert!(!function_keys.emit_by_name::<bool>("key-pressed", &[&key, &code, &empty]));

            // The presses go straight to the controller. That the capture phase really runs before
            // GTK's bindings is a property of event dispatch, checked by hand on the desktop.
            let expected = "^[[17~^[[19~^[[21~^[[17;2~^[[19;2~^[[21;2~^[[15~";
            let mut text = String::new();
            for _ in 0..60 {
                pump(50);
                text = ui.terminal.borrow().session().visible_text().join("\n");
                if text.contains(expected) {
                    break;
                }
            }
            assert!(
                text.contains(expected),
                "F5–F10 must reach the shell: {text:?}"
            );
            assert_eq!(
                ui.terminal.borrow().tabs.len(),
                1,
                "no shortcut was performed"
            );
        });
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_function_keys_require_terminal_or_tab_focus() {
        fn find_widget(widget: &gtk4::Widget, class: &str) -> Option<gtk4::Widget> {
            if widget.has_css_class(class) {
                return Some(widget.clone());
            }
            let mut child = widget.first_child();
            while let Some(widget) = child {
                if let Some(found) = find_widget(&widget, class) {
                    return Some(found);
                }
                child = widget.next_sibling();
            }
            None
        }

        with_function_key_window(|ui, function_keys, pump| {
            let header = find_widget(ui.window.upcast_ref(), "korterm-main-header")
                .unwrap()
                .downcast::<gtk4::HeaderBar>()
                .unwrap();
            let button = gtk4::Button::with_label("Nonterminal test control");
            header.pack_start(&button);
            assert!(button.grab_focus());
            let before = ui.terminal.borrow().session().visible_text();
            let controllers = ui.window.observe_controllers();
            let bubble = (0..controllers.n_items())
                .filter_map(|index| {
                    controllers
                        .item(index)?
                        .downcast::<gtk4::EventControllerKey>()
                        .ok()
                })
                .find(|controller| controller.name().as_deref() == Some("terminal-keys"))
                .unwrap();
            for controller in [function_keys, &bubble] {
                for key in [gdk::Key::F6, gdk::Key::F8, gdk::Key::F10] {
                    assert!(!controller.emit_by_name::<bool>(
                        "key-pressed",
                        &[&key, &0_u32, &gdk::ModifierType::empty()],
                    ));
                }
            }
            pump(150);
            assert_eq!(ui.terminal.borrow().session().visible_text(), before);

            // A global bound action still runs from a nonterminal button.
            let mut bindings = std::collections::BTreeMap::new();
            bindings.insert("next-split".into(), "F6".into());
            ui.terminal.borrow_mut().bindings = shortcut::Bindings::from_settings(&bindings, false);
            assert!(function_keys.emit_by_name::<bool>(
                "key-pressed",
                &[&gdk::Key::F6, &0_u32, &gdk::ModifierType::empty()],
            ));
            ui.terminal.borrow_mut().bindings =
                shortcut::Bindings::from_settings(&std::collections::BTreeMap::new(), false);

            // A single tab hides the strip; add a second so the tab controls are in the tree.
            ui.new_tab();
            ui.refresh();
            pump(150);
            let before = ui.terminal.borrow().session().visible_text();
            let tab = find_widget(ui.window.upcast_ref(), "session-tab").unwrap();
            assert!(tab.grab_focus());
            ui.terminal.borrow_mut().popup_open = true;
            assert!(!function_keys.emit_by_name::<bool>(
                "key-pressed",
                &[&gdk::Key::F8, &0_u32, &gdk::ModifierType::empty()],
            ));
            ui.terminal.borrow_mut().popup_open = false;
            ui.quick.open_list();
            assert!(ui.quick.interaction_active());
            // Exercise the quick-interaction guard independently of popup_open and text focus.
            ui.terminal.borrow_mut().popup_open = false;
            assert!(tab.grab_focus());
            assert!(!function_keys.emit_by_name::<bool>(
                "key-pressed",
                &[&gdk::Key::F10, &0_u32, &gdk::ModifierType::empty()],
            ));
            ui.quick.open_list();
            pump(150);
            assert_eq!(ui.terminal.borrow().session().visible_text(), before);
            assert!(tab.grab_focus());
            for key in [gdk::Key::F6, gdk::Key::F8, gdk::Key::F10] {
                assert!(function_keys.emit_by_name::<bool>(
                    "key-pressed",
                    &[&key, &0_u32, &gdk::ModifierType::empty()],
                ));
            }
            pump(300);
            let text = ui.terminal.borrow().session().visible_text().join("\n");
            assert!(text.contains("^[[17~^[[19~^[[21~"), "{text:?}");
            header.remove(&button);
        });
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_unavailable_bound_navigation_never_writes_to_pty() {
        with_function_key_window(|ui, function_keys, pump| {
            let before = ui.terminal.borrow().session().visible_text();
            for (name, action) in [
                ("next-split", shortcut::Action::NextSplit),
                ("previous-split", shortcut::Action::PreviousSplit),
                ("next-session", shortcut::Action::NextSession),
                ("previous-session", shortcut::Action::PreviousSession),
            ] {
                assert!(!ui.can_perform(action));
                let mut bindings = std::collections::BTreeMap::new();
                bindings.insert(name.into(), "F6".into());
                ui.terminal.borrow_mut().bindings =
                    shortcut::Bindings::from_settings(&bindings, false);
                assert!(function_keys.emit_by_name::<bool>(
                    "key-pressed",
                    &[&gdk::Key::F6, &0_u32, &gdk::ModifierType::empty()],
                ));
            }
            pump(150);
            assert_eq!(ui.terminal.borrow().session().visible_text(), before);

            // Disabled plugin bindings and explicitly unbound navigation retain passthrough.
            let mut bindings = std::collections::BTreeMap::new();
            bindings.insert("next-split".into(), String::new());
            bindings.insert("toggle-hosts".into(), "F6".into());
            ui.terminal.borrow_mut().bindings = shortcut::Bindings::from_settings(&bindings, false);
            for key in [gdk::Key::F6, gdk::Key::F8] {
                assert!(function_keys.emit_by_name::<bool>(
                    "key-pressed",
                    &[&key, &0_u32, &gdk::ModifierType::empty()],
                ));
            }
            pump(300);
            let text = ui.terminal.borrow().session().visible_text().join("\n");
            assert!(text.contains("^[[17~^[[19~"), "{text:?}");
        });
    }

    #[test]
    fn playback_keys_allow_lock_modifiers_and_ignore_command_mods() {
        let empty = gdk::ModifierType::empty();
        let num = gdk::ModifierType::from_bits_retain(1 << 4); // X11 Mod2 (NumLock)
        let caps = gdk::ModifierType::LOCK_MASK;
        let shift = gdk::ModifierType::SHIFT_MASK;
        let ctrl = gdk::ModifierType::CONTROL_MASK;

        assert_eq!(
            playback_key_action(gdk::Key::space, gdk::Key::space, empty),
            Some(PlaybackKey::TogglePause)
        );
        assert_eq!(
            playback_key_action(gdk::Key::space, gdk::Key::space, num | caps),
            Some(PlaybackKey::TogglePause)
        );
        assert_eq!(
            playback_key_action(gdk::Key::space, gdk::Key::space, shift),
            None
        );
        assert_eq!(
            playback_key_action(gdk::Key::r, gdk::Key::r, empty),
            Some(PlaybackKey::Restart)
        );
        assert_eq!(
            playback_key_action(gdk::Key::R, gdk::Key::R, num | caps | shift),
            Some(PlaybackKey::Restart)
        );
        // Non-Latin layout letter (e.g. Cyrillic) mapped via latin_keyval.
        assert_eq!(
            playback_key_action(gdk::Key::Cyrillic_ka, gdk::Key::r, num),
            Some(PlaybackKey::Restart)
        );
        assert_eq!(playback_key_action(gdk::Key::r, gdk::Key::r, ctrl), None);
    }

    #[test]
    fn replay_snapshot_hides_cursor_but_tracks_its_recorded_row() {
        let palette = Settings::default()
            .resolved_palette(&Theme::builtin())
            .unwrap();
        for (output, shape) in [
            (b"\x1b[6;1H\x1b[?25h".as_slice(), CursorShape::Block),
            (
                b"\x1b[?1049h\x1b[6;1H\x1b[?25l".as_slice(),
                CursorShape::Hidden,
            ),
        ] {
            let session = Session::replay(
                SessionOptions {
                    size: Some(TermSize::new(20, 6)),
                    ..SessionOptions::default()
                },
                output.to_vec(),
            )
            .expect("read-only playback");
            assert_eq!(
                session.with_term(|term| term.renderable_content().cursor.shape),
                shape
            );
            let snap = snapshot(&session, &palette, true, None);
            assert_eq!(snap.cursor, None);
            assert_eq!(snap.cursor_row, Some(5));
            assert_eq!(replay_live_auto_skip_top(&session, 4), 2);
        }
    }

    #[test]
    fn compute_replay_viewport_tracks_overflow_and_alt_screen() {
        // No overflow keeps skip_top at zero.
        let rv = compute_replay_viewport(24, 24, 10, 0, false, Some(23), Some(23), None);
        assert_eq!(rv.overflow, 0);
        assert_eq!(rv.skip_top, 0);

        // Zero visible_lines clamps safely to 1.
        let rv = compute_replay_viewport(10, 0, 0, 0, false, Some(4), Some(4), None);
        assert_eq!(rv.visible_lines, 1);
        assert_eq!(rv.overflow, 9);
        assert_eq!(rv.skip_top, 4);

        // Empty screen with no content or cursor starts at top.
        let rv = compute_replay_viewport(30, 24, 0, 0, false, None, None, None);
        assert_eq!(rv.auto_skip_top, 0);
        assert_eq!(rv.skip_top, 0);

        // Pinned top above overflow is clamped.
        let rv = compute_replay_viewport(30, 24, 0, 0, false, Some(29), Some(29), Some(99));
        assert_eq!(rv.skip_top, 6);

        // Recorded 30 rows played inside 24 visible rows follows the active bottom.
        let rv = compute_replay_viewport(30, 24, 5, 0, false, Some(27), Some(28), None);
        assert_eq!(rv.overflow, 6);
        assert_eq!(rv.auto_skip_top, 5);
        assert_eq!(rv.skip_top, 5);

        // Scrolling into history resets skip_top to zero.
        let rv = compute_replay_viewport(30, 24, 5, 2, false, Some(27), Some(28), Some(3));
        assert_eq!(rv.skip_top, 0);

        // Alt-screen follows the cursor row only, not lower blank/status chrome unless cursor is there.
        let rv = compute_replay_viewport(30, 24, 0, 0, true, Some(29), Some(10), None);
        assert_eq!(rv.auto_skip_top, 0);
        assert_eq!(rv.skip_top, 0);
        let rv = compute_replay_viewport(30, 24, 0, 0, true, Some(29), Some(27), None);
        assert_eq!(rv.auto_skip_top, 4);
        assert_eq!(rv.skip_top, 4);
    }

    #[test]
    fn scroll_replay_delta_bridges_grid_overflow_and_history() {
        let options = SessionOptions {
            size: Some(TermSize::new(20, 6)),
            ..SessionOptions::default()
        };
        let lines = (0..10)
            .map(|i| format!("line {i}\r\n"))
            .collect::<String>()
            .into_bytes();
        let session = Session::replay(options, lines).expect("replay session");
        let history = session.with_term(|t| t.grid().history_size());
        assert!(history >= 2);
        let pinned = Cell::new(None);

        // 6 screen lines viewed in 4 visible rows -> overflow = 2.
        let rv = compute_replay_viewport(6, 4, history, 0, false, Some(5), Some(5), pinned.get());
        assert_eq!(rv.skip_top, 2);

        // Scroll up 1 stays inside overflow without moving history display_offset.
        scroll_replay_delta(&session, &pinned, rv, 1);
        assert_eq!(pinned.get(), Some(1));
        assert_eq!(session.with_term(|t| t.grid().display_offset()), 0);

        // Scroll up 3 consumes remaining 1 overflow row and moves 2 rows into history.
        let rv = compute_replay_viewport(6, 4, history, 0, false, Some(5), Some(5), pinned.get());
        scroll_replay_delta(&session, &pinned, rv, 3);
        assert_eq!(pinned.get(), Some(0));
        assert_eq!(session.with_term(|t| t.grid().display_offset()), 2);

        // Exiting history with rest=1 advances skip_top by 1 without snapping to live bottom,
        // even when scrolled auto_skip_top is bogus (0).
        let rv = compute_replay_viewport(6, 4, history, 2, false, None, None, pinned.get());
        assert_eq!(rv.auto_skip_top, 0);
        scroll_replay_delta(&session, &pinned, rv, -3);
        assert_eq!(session.with_term(|t| t.grid().display_offset()), 0);
        assert_eq!(pinned.get(), Some(1));

        // Scrolling down 1 more lands on live auto_skip_top (2) and resumes auto-follow.
        let live_auto = replay_live_auto_skip_top(&session, 4);
        assert_eq!(live_auto, 2);
        let rv = compute_replay_viewport(6, 4, history, 0, false, Some(5), Some(5), pinned.get());
        scroll_replay_delta(&session, &pinned, rv, -1);
        assert_eq!(pinned.get(), None);

        // Main screen with auto_skip_top < overflow: scrolling down stays pinned (does not bounce).
        let rv = compute_replay_viewport(6, 4, 0, 0, false, Some(1), Some(1), None);
        assert_eq!(rv.auto_skip_top, 0);
        scroll_replay_delta(&session, &pinned, rv, -1);
        assert_eq!(pinned.get(), Some(1));

        // Alt-screen with auto_skip_top < overflow: scrolling to overflow stays pinned.
        let alt_session = Session::replay(
            SessionOptions {
                size: Some(TermSize::new(20, 6)),
                ..SessionOptions::default()
            },
            b"\x1b[?1049h\x1b[1;1Htop".to_vec(),
        )
        .expect("alt replay session");
        let alt_pinned = Cell::new(None);
        let rv = compute_replay_viewport(6, 4, 0, 0, true, None, Some(0), None);
        assert_eq!(rv.auto_skip_top, 0);
        scroll_replay_delta(&alt_session, &alt_pinned, rv, -2);
        assert_eq!(alt_pinned.get(), Some(2));

        // Search reveal math when display_offset > 0 leaves match below visible_lines:
        // line 5 at display_offset=2, skip_top=0 -> visual_row = 7 >= 4 -> scroll down 4.
        let rv = compute_replay_viewport(6, 4, history, 2, false, None, None, Some(0));
        session.scroll(Scroll::Delta(2));
        let visual_row = 5_i32 + rv.display_offset as i32 - rv.skip_top as i32;
        assert_eq!(visual_row, 7);
        let down = visual_row - (rv.visible_lines as i32 - 1);
        scroll_replay_delta(&session, &pinned, rv, -down);
        assert_eq!(session.with_term(|t| t.grid().display_offset()), 0);
        assert_eq!(pinned.get(), None);
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_startup_visible_panels_highlight_header_buttons() {
        use gtk4::prelude::*;

        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let app = gtk4::Application::builder()
            .application_id("org.korterm.test.startup_panel_highlight")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>)
            .expect("register test application");

        let mut settings = Settings::default();
        settings.tray_icon = false;
        settings.confirm_close = false;
        settings.restore_tabs = false;
        settings.quick_commands = true;
        settings.quick_commands_bar_visible = true;
        settings.ssh_manager = true;
        settings.ssh_manager_panel_visible = true;
        settings.ai_assistant = true;

        let themes = Theme::builtin().to_vec();
        let palette = settings.resolved_palette(&themes).expect("palette");
        let font = settings.font.clone();
        let behavior = Behavior::from_settings(&settings);
        let startup = Startup {
            active_profile: Rc::new(RefCell::new(profiles::ActiveProfile {
                target: profiles::ProfileTarget::Named(profiles::DEFAULT_PROFILE.into()),
                path: None,
                explicit_cli: true,
            })),
            behavior,
            font,
            palette,
            options: SessionOptions {
                shell: Some(("/bin/sh".into(), vec!["-c".into(), "sleep 5".into()])),
                ..SessionOptions::default()
            },
            settings,
            themes,
        };

        let (tx, _rx) = std::sync::mpsc::sync_channel(8);
        let tray_manager = Rc::new(tray::Manager::new(
            tx,
            "org.korterm.test.startup_panel_highlight",
            "test",
        ));
        let windows: Windows = Rc::new(RefCell::new(Vec::new()));
        assert!(open_window(
            &app,
            &startup,
            &windows,
            tray_manager,
            false,
            false
        ));

        let ui = windows.borrow()[0].clone();
        assert!(ui.quick.widget.get_visible());
        assert!(ui.chrome.quick_active());
        assert!(ui.hosts.widget.get_visible());
        assert!(ui.chrome.hosts_active());
        assert!(!ui.ai.widget.get_visible());
        assert!(!ui.chrome.ai_active());

        ui.toggle_quick_bar();
        assert!(!ui.chrome.quick_active());
        ui.toggle_quick_bar();
        assert!(ui.chrome.quick_active());

        ui.toggle_hosts();
        assert!(!ui.chrome.hosts_active());
        ui.toggle_hosts();
        assert!(ui.chrome.hosts_active());

        ui.quitting.set(true);
        ui.window.close();
        while glib::MainContext::default().iteration(false) {}
    }
}
