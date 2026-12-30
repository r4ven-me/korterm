//! Optional workspace persistence. SSH placeholders never create a child process.
//!
//! The file contains connection descriptions, not passwords, commands or terminal output.
#[cfg(test)]
#[path = "session_restore/tests.rs"]
mod integration_tests;

use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;

const VERSION: u32 = 1;
const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_WINDOWS: usize = 16;
const MAX_WORKSPACES: usize = 64;
const MAX_AREAS: usize = 32;
const MAX_RESTORED_TABS: usize = 512;
/// Area identifiers only grow while the program runs, so the limit is far above any real count.
const MAX_AREA_ID: usize = u32::MAX as usize;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedState {
    version: u32,
    windows: Vec<SavedWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedWindow {
    current: usize,
    workspaces: Vec<SavedWorkspace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedWorkspace {
    name: Option<String>,
    focus: usize,
    arrangement: SavedLayout,
    areas: Vec<SavedArea>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedArea {
    id: usize,
    active: usize,
    tabs: Vec<SavedTab>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTab {
    title: Option<String>,
    directory: Option<PathBuf>,
    accent: Option<String>,
    ssh: Option<String>,
    alias: Option<String>,
    host: Option<korterm_ssh::Host>,
    ssh_group: Option<String>,
    stack: Option<SavedStack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedStack {
    key: u64,
    name: String,
    color: String,
    ssh_group: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum SavedLayout {
    Leaf(usize),
    Split {
        vertical: bool,
        ratio: f32,
        first: Box<SavedLayout>,
        second: Box<SavedLayout>,
    },
}

impl From<&layout::Node> for SavedLayout {
    fn from(node: &layout::Node) -> Self {
        match node {
            layout::Node::Leaf(id) => Self::Leaf(*id),
            layout::Node::Split {
                vertical,
                ratio,
                first,
                second,
            } => Self::Split {
                vertical: *vertical,
                ratio: *ratio,
                first: Box::new(Self::from(first.as_ref())),
                second: Box::new(Self::from(second.as_ref())),
            },
        }
    }
}

impl SavedLayout {
    fn restore(&self, depth: usize) -> Option<layout::Node> {
        if depth > MAX_AREAS {
            return None;
        }
        Some(match self {
            Self::Leaf(id) => layout::Node::leaf(*id),
            Self::Split {
                vertical,
                ratio,
                first,
                second,
            } => {
                if !ratio.is_finite()
                    || !(layout::MIN_RATIO..=1.0 - layout::MIN_RATIO).contains(ratio)
                {
                    return None;
                }
                layout::Node::Split {
                    vertical: *vertical,
                    ratio: *ratio,
                    first: Box::new(first.restore(depth + 1)?),
                    second: Box::new(second.restore(depth + 1)?),
                }
            }
        })
    }
}

fn valid_color(color: &str) -> bool {
    color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|c| c.is_ascii_hexdigit())
}

fn valid_destination(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 1024
        && !value.starts_with('-')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:@[]%+".contains(c))
}

fn start_saved_session(
    mut options: SessionOptions,
    saved: &SavedTab,
) -> std::io::Result<(Session, Option<String>)> {
    let pending = saved.alias.clone().or_else(|| saved.ssh.clone());
    // A restored local tab starts a shell, never a saved profile command.
    options.shell = None;
    options.working_directory = saved.directory.clone().filter(|path| path.is_dir());
    let session = if pending.is_some() {
        Session::replay(options, Vec::new())?
    } else {
        Session::spawn(options)?
    };
    Ok((session, pending))
}

impl SavedState {
    fn validate(&self) -> Result<(), &'static str> {
        if self.version != VERSION || self.windows.is_empty() || self.windows.len() > MAX_WINDOWS {
            return Err(crate::i18n::text(
                "unsupported or invalid saved window list",
                "неподдерживаемый или некорректный список сохранённых окон",
            ));
        }
        let mut total = 0;
        for window in &self.windows {
            if window.workspaces.is_empty()
                || window.workspaces.len() > MAX_WORKSPACES
                || window.current >= window.workspaces.len()
            {
                return Err(crate::i18n::text(
                    "invalid saved session list",
                    "некорректный список сохранённых сеансов",
                ));
            }
            for ws in &window.workspaces {
                if ws.areas.is_empty() || ws.areas.len() > MAX_AREAS {
                    return Err(crate::i18n::text(
                        "invalid saved terminal areas",
                        "некорректные сохранённые области терминала",
                    ));
                }
                let ids: HashSet<_> = ws.areas.iter().map(|a| a.id).collect();
                if ids.len() != ws.areas.len()
                    || !ids.contains(&ws.focus)
                    || ids.iter().any(|id| *id > MAX_AREA_ID)
                {
                    return Err(crate::i18n::text(
                        "invalid saved terminal area identifiers",
                        "некорректные идентификаторы сохранённых областей терминала",
                    ));
                }
                let node = ws.arrangement.restore(0).ok_or(crate::i18n::text(
                    "invalid saved layout",
                    "некорректная сохранённая компоновка",
                ))?;
                let leaves = node.leaves();
                if leaves.len() != ids.len()
                    || leaves.iter().copied().collect::<HashSet<_>>() != ids
                {
                    return Err(crate::i18n::text(
                        "saved layout does not match terminal areas",
                        "сохранённая компоновка не соответствует областям терминала",
                    ));
                }
                for area in &ws.areas {
                    if area.tabs.is_empty()
                        || area.tabs.len() > MAX_RESTORED_TABS
                        || area.active >= area.tabs.len()
                    {
                        return Err(crate::i18n::text(
                            "invalid saved tab list",
                            "некорректный список сохранённых вкладок",
                        ));
                    }
                    total += area.tabs.len();
                    if total > MAX_RESTORED_TABS {
                        return Err(crate::i18n::text(
                            "too many saved tabs",
                            "слишком много сохранённых вкладок",
                        ));
                    }
                    for tab in &area.tabs {
                        if tab.ssh.as_deref().is_some_and(|v| !valid_destination(v))
                            || tab.alias.as_deref().is_some_and(|v| !valid_destination(v))
                            || tab.accent.as_deref().is_some_and(|v| !valid_color(v))
                            || tab.stack.as_ref().is_some_and(|s| !valid_color(&s.color))
                        {
                            return Err(crate::i18n::text(
                                "invalid saved tab metadata",
                                "некорректные метаданные сохранённой вкладки",
                            ));
                        }
                        if let Some(host) = &tab.host {
                            host.validate().map_err(|_| {
                                crate::i18n::text(
                                    "invalid saved SSH host",
                                    "некорректный сохранённый SSH-узел",
                                )
                            })?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn state_path() -> Option<PathBuf> {
    Some(settings::config_dir()?.join("tab-sessions.yaml"))
}

fn read_state() -> Result<Option<SavedState>, Box<dyn std::error::Error>> {
    let Some(path) = state_path() else {
        return Ok(None);
    };
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    // No symlink and no FIFO: opening a FIFO would block the start.
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if !file.metadata()?.is_file() {
        return Err(crate::i18n::text(
            "saved tabs file is not a regular file",
            "файл сохранённых вкладок не является обычным файлом",
        )
        .into());
    }
    let mut text = String::new();
    file.take(MAX_STATE_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_STATE_BYTES {
        return Err(crate::i18n::text(
            "saved tabs file is too large",
            "файл сохранённых вкладок слишком велик",
        )
        .into());
    }
    let state: SavedState = serde_yaml_ng::from_str(&text)?;
    state.validate()?;
    Ok(Some(state))
}

thread_local! {
    static RESTORE_QUEUE: RefCell<VecDeque<SavedWindow>> = const { RefCell::new(VecDeque::new()) };
    static SAVE_PENDING: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    static LAST_SAVED: RefCell<String> = const { RefCell::new(String::new()) };
    static CONTROLS: RefCell<HashMap<usize, RestoreControls>> = RefCell::new(HashMap::new());
    static RESTORING_WINDOW: Cell<bool> = const { Cell::new(false) };
    static SAVE_BLOCKED: Cell<bool> = const { Cell::new(false) };
}

/// A bootstrap placeholder prevents profile commands from running before restoration.
pub(super) fn initial_session(
    options: SessionOptions,
    restore_primary: bool,
) -> std::io::Result<Session> {
    let restoring = RESTORING_WINDOW.with(Cell::get)
        || (restore_primary
            && state_path().is_none_or(|path| presence_needs_placeholder(path.try_exists())));
    session_before_restore(options, restoring)
}

fn presence_needs_placeholder(presence: std::io::Result<bool>) -> bool {
    // A permissions error is not proof that no saved session exists.
    presence.unwrap_or(true)
}

fn session_before_restore(options: SessionOptions, restoring: bool) -> std::io::Result<Session> {
    if restoring {
        Session::replay(options, Vec::new())
    } else {
        Session::spawn(options)
    }
}

struct RestoreControls {
    signature: String,
    widgets: Vec<gtk4::Widget>,
}

impl Terminal {
    fn saved_stack(&self, tab: u64) -> Option<SavedStack> {
        self.tab_stacks.stack_for(tab).map(|stack| SavedStack {
            key: stack.id,
            name: stack.name.clone(),
            color: stack.color.clone(),
            ssh_group: stack.ssh_group.clone(),
        })
    }

    fn restore_stacks(&mut self, stacks: Vec<(SavedStack, Vec<u64>)>) {
        let restored = stacks
            .into_iter()
            .enumerate()
            .map(|(id, (saved, members))| tab_stacks::Stack {
                id: id as u64,
                name: saved.name,
                color: saved.color,
                ssh_group: saved.ssh_group,
                last_active: members[0],
                members,
            })
            .collect();
        self.tab_stacks.load(restored);
        let active: Vec<_> = self
            .all_group_tabs()
            .into_iter()
            .filter_map(|(ws, group, tabs)| {
                let pos = self.workspace_pos(ws)?;
                let active = if pos == self.current {
                    self.tabs_of(group)?.1
                } else {
                    let stored = &self.workspaces[pos];
                    group_tabs(
                        stored.focus,
                        &stored.tabs,
                        stored.active,
                        &stored.groups,
                        group,
                    )?
                    .1
                };
                tabs.get(active).map(|tab| tab.id)
            })
            .collect();
        for tab in active {
            self.tab_stacks.activate(tab);
        }
    }

    fn saved_window(&self) -> Option<SavedWindow> {
        let mut workspaces = Vec::new();
        for (pos, ws) in self.workspaces.iter().enumerate() {
            let (focus, arrangement) = if pos == self.current {
                (self.focus, &self.arrangement)
            } else {
                (ws.focus, &ws.arrangement)
            };
            let mut areas = Vec::new();
            for group in arrangement.leaves() {
                let (tabs, active) = if pos == self.current {
                    self.tabs_of(group)?
                } else {
                    group_tabs(ws.focus, &ws.tabs, ws.active, &ws.groups, group)?
                };
                let active_id = tabs.get(active).map(|t| t.id);
                let mut saved_active = 0;
                let mut saved_tabs = Vec::new();
                for tab in tabs.iter().filter(|t| !t.playback) {
                    if Some(tab.id) == active_id {
                        saved_active = saved_tabs.len();
                    }
                    let stack = self.saved_stack(tab.id);
                    // Metadata that would not pass validation is dropped for this tab, so one odd
                    // host label cannot stop every window from being saved.
                    let valid_name =
                        |name: &Option<String>| name.clone().filter(|name| valid_destination(name));
                    let remote = tab.pending_ssh.is_some()
                        || tab.ssh_pinned
                        || tab.ssh.is_some()
                        || (tab.ssh_alias.is_some()
                            && tab
                                .panes
                                .iter()
                                .any(|pane| pane.id == 0 && pane.exited.is_some()));
                    saved_tabs.push(SavedTab {
                        title: tab.custom_title.clone(),
                        directory: if tab.ssh.is_none() {
                            tab.active().working_directory().or_else(|| tab.cwd.clone())
                        } else {
                            None
                        },
                        accent: tab.accent.clone(),
                        ssh: if remote { valid_name(&tab.ssh) } else { None },
                        alias: if remote {
                            valid_name(&tab.ssh_alias)
                        } else {
                            None
                        },
                        host: if remote {
                            tab.ssh_host.clone().filter(|host| host.validate().is_ok())
                        } else {
                            None
                        },
                        ssh_group: if remote { tab.ssh_group.clone() } else { None },
                        stack,
                    });
                }
                // Playback-only areas cannot be restored as live terminal sessions.
                if saved_tabs.is_empty() {
                    saved_tabs.push(SavedTab {
                        title: None,
                        directory: None,
                        accent: None,
                        ssh: None,
                        alias: None,
                        host: None,
                        ssh_group: None,
                        stack: None,
                    });
                }
                areas.push(SavedArea {
                    id: group,
                    active: saved_active,
                    tabs: saved_tabs,
                });
            }
            workspaces.push(SavedWorkspace {
                name: self.session_names.get(&ws.id).cloned(),
                focus,
                arrangement: SavedLayout::from(arrangement),
                areas,
            });
        }
        Some(SavedWindow {
            current: self.current,
            workspaces,
        })
    }

    pub(super) fn restore_saved_tabs(&mut self) {
        if !self.settings.restore_tabs {
            return;
        }
        match read_state() {
            Ok(Some(mut state)) => {
                let first = state.windows.remove(0);
                match self.restore_window(first) {
                    Ok(()) => {
                        RESTORE_QUEUE.with(|queue| *queue.borrow_mut() = state.windows.into())
                    }
                    Err(err) => {
                        SAVE_BLOCKED.with(|blocked| blocked.set(true));
                        eprintln!(
                            "korterm: {}: {err}",
                            crate::i18n::text(
                                "cannot restore tabs; preserving the existing file",
                                "не удалось восстановить вкладки; существующий файл сохранён"
                            )
                        );
                    }
                }
            }
            Ok(None) => (),
            Err(err) => {
                // Keep an unreadable snapshot intact instead of replacing it with one empty tab.
                SAVE_BLOCKED.with(|blocked| blocked.set(true));
                eprintln!(
                    "korterm: {}: {err}",
                    crate::i18n::text(
                        "cannot read saved tabs; preserving the existing file",
                        "не удалось прочитать сохранённые вкладки; существующий файл сохранён"
                    )
                );
            }
        }
        self.ensure_live_fallback();
    }

    fn ensure_live_fallback(&mut self) {
        let bootstrap = self.tabs.first().is_some_and(|tab| {
            tab.pending_ssh.is_none() && !tab.playback && tab.active().is_replay()
        });
        if !bootstrap {
            return;
        }
        let mut options = self.session_options.clone();
        options.shell = None;
        options.working_directory = None;
        match Session::spawn(options) {
            Ok(session) => {
                let tab = &mut self.tabs[0];
                tab.panes = vec![Pane::new(0, session, self.default_points)];
            }
            Err(err) => eprintln!(
                "korterm: {}: {err}",
                crate::i18n::text(
                    "cannot start fallback shell",
                    "не удалось запустить резервную оболочку"
                )
            ),
        }
    }

    fn restore_window(&mut self, saved: SavedWindow) -> std::io::Result<()> {
        let mut workspaces = Vec::new();
        let mut stacks = Vec::new();
        let mut names = HashMap::new();
        for (ws_id, ws) in saved.workspaces.into_iter().enumerate() {
            if let Some(name) = ws.name {
                names.insert(ws_id, truncate_title(&name));
            }
            let mut groups = Vec::new();
            for area in ws.areas {
                let mut tabs = Vec::new();
                let mut area_stacks: BTreeMap<u64, (SavedStack, Vec<u64>)> = BTreeMap::new();
                for saved in area.tabs {
                    let (session, pending) =
                        start_saved_session(self.session_options.clone(), &saved)?;
                    let id = self.next_tab_id;
                    self.next_tab_id = self.next_tab_id.saturating_add(1);
                    let mut tab = Tab::new(id, session, self.default_points);
                    tab.custom_title = saved.title.map(|title| truncate_title(&title));
                    tab.accent = saved.accent;
                    tab.ssh = saved.ssh.or_else(|| pending.clone());
                    tab.ssh_pinned = pending.is_some();
                    tab.ssh_alias = saved.alias;
                    tab.ssh_host = saved.host;
                    tab.ssh_group = saved.ssh_group;
                    tab.pending_ssh = pending;
                    if let Some(stack) = saved.stack {
                        area_stacks
                            .entry(stack.key)
                            .or_insert_with(|| (stack, Vec::new()))
                            .1
                            .push(id);
                    }
                    tabs.push(tab);
                }
                stacks.extend(area_stacks.into_values());
                groups.push(TabGroup {
                    id: area.id,
                    tabs,
                    active: area.active,
                });
            }
            let focus_pos = groups.iter().position(|g| g.id == ws.focus).unwrap_or(0);
            let focus = groups[focus_pos].id;
            let tabs = std::mem::take(&mut groups[focus_pos].tabs);
            let active = groups[focus_pos].active;
            let next_group = groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
            workspaces.push(Workspace {
                id: ws_id,
                tabs,
                active,
                groups,
                focus,
                arrangement: ws
                    .arrangement
                    .restore(0)
                    .unwrap_or_else(|| layout::Node::leaf(focus)),
                zoomed_group: false,
                next_group,
            });
        }
        let current = saved.current.min(workspaces.len() - 1);
        let id = workspaces[current].id;
        let selected = std::mem::replace(&mut workspaces[current], Workspace::slot(id));
        // Commit only after every local session has started successfully.
        self.tabs = selected.tabs;
        self.active = selected.active;
        self.focus = selected.focus;
        self.groups = selected.groups;
        self.arrangement = selected.arrangement;
        self.next_group = selected.next_group;
        self.workspaces = workspaces;
        self.current = current;
        self.session_names = names;
        self.restore_stacks(stacks);
        Ok(())
    }
}

/// Save every window together, so an auxiliary window cannot overwrite the primary window.
pub(super) fn save_windows(ui: &Ui) {
    save_windows_except(ui, false);
}

/// Like `save_windows`, but leaves out `ui` itself when it is being closed on its own, so the
/// next start does not bring back a window the user closed.
pub(super) fn save_windows_without(ui: &Ui) {
    save_windows_except(ui, true);
}

fn save_windows_except(ui: &Ui, skip_self: bool) {
    let explicit_cli = ui.active_profile.borrow().explicit_cli;
    if explicit_cli {
        return;
    }
    let Some(windows) = ui.windows.upgrade() else {
        return;
    };
    let list = windows.borrow();
    let mut enabled = false;
    let saved: Vec<_> = list
        .iter()
        .filter(|window| !(skip_self && std::ptr::eq(&***window, ui)))
        .filter_map(|window| {
            let t = window.terminal.borrow();
            enabled |= t.settings.restore_tabs;
            t.settings.restore_tabs.then(|| t.saved_window()).flatten()
        })
        .collect();
    let Some(path) = state_path() else { return };
    persist_windows_to_path(&path, explicit_cli, enabled, saved);
}

fn persist_windows_to_path(
    path: &std::path::Path,
    explicit_cli: bool,
    enabled: bool,
    saved: Vec<SavedWindow>,
) {
    if explicit_cli {
        return;
    }
    if saved.is_empty() && enabled {
        // The option is on but no window could be described just now: keep the old snapshot.
        return;
    }
    if saved.is_empty() {
        // Turning the option off must not leave an old session available for later restoration.
        if let Err(err) = std::fs::remove_file(path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "korterm: {}: {err}",
                    crate::i18n::text(
                        "cannot remove saved tabs",
                        "не удалось удалить сохранённые вкладки"
                    )
                );
            }
        }
        LAST_SAVED.with(|last| last.borrow_mut().clear());
        SAVE_BLOCKED.with(|blocked| blocked.set(false));
        return;
    }
    let state = SavedState {
        version: VERSION,
        windows: saved,
    };
    if SAVE_BLOCKED.with(Cell::get) {
        return;
    }
    if let Err(err) = state.validate() {
        eprintln!(
            "korterm: {}: {err}",
            crate::i18n::text(
                "cannot save tabs; keeping the previous snapshot",
                "не удалось сохранить вкладки; оставлен предыдущий снимок"
            )
        );
        return;
    }
    let text = match serde_yaml_ng::to_string(&state) {
        Ok(text) => text,
        Err(err) => {
            eprintln!(
                "korterm: {}: {err}",
                crate::i18n::text(
                    "cannot serialize saved tabs",
                    "не удалось сериализовать сохранённые вкладки"
                )
            );
            return;
        }
    };
    if text.len() as u64 > MAX_STATE_BYTES {
        eprintln!(
            "korterm: {}",
            crate::i18n::text(
                "cannot save tabs; snapshot exceeds 4 MiB; keeping the previous snapshot",
                "не удалось сохранить вкладки; снимок превышает 4 МиБ; оставлен предыдущий снимок"
            )
        );
        return;
    }
    if LAST_SAVED.with(|last| *last.borrow() == text) {
        return;
    }
    match korterm_core::files::write_private(path, &text) {
        Ok(()) => LAST_SAVED.with(|last| *last.borrow_mut() = text),
        Err(err) => eprintln!(
            "korterm: {}: {err}",
            crate::i18n::text("cannot save tabs", "не удалось сохранить вкладки")
        ),
    }
}

fn request_save(ui: &Ui) {
    SAVE_PENDING.with(|pending| {
        if pending.borrow().is_some() {
            return;
        }
        let weak = ui.this.clone();
        *pending.borrow_mut() = Some(glib::timeout_add_local_once(
            Duration::from_millis(400),
            move || {
                SAVE_PENDING.with(|pending| pending.borrow_mut().take());
                if let Some(ui) = weak.upgrade() {
                    save_windows(&ui);
                }
            },
        ));
    });
}

pub(super) fn attach_restore_controls(ui: &Rc<Ui>) {
    let key = ui.window.as_ptr() as usize;
    ui.window.connect_destroy(move |_| {
        CONTROLS.with(|controls| {
            controls.borrow_mut().remove(&key);
        });
    });
    if ui.primary.get() {
        let queue = RESTORE_QUEUE.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
        if !queue.is_empty() {
            let weak = ui.this.clone();
            glib::idle_add_local_once(move || {
                let Some(ui) = weak.upgrade() else { return };
                for saved in queue {
                    let Some(windows) = ui.windows.upgrade() else {
                        break;
                    };
                    let count = windows.borrow().len();
                    RESTORING_WINDOW.with(|restoring| restoring.set(true));
                    ui.new_window();
                    RESTORING_WINDOW.with(|restoring| restoring.set(false));
                    let next = windows.borrow().last().cloned();
                    if windows.borrow().len() <= count {
                        // The windows still in the queue are not open, so a save would drop them.
                        SAVE_BLOCKED.with(|blocked| blocked.set(true));
                        eprintln!(
                            "korterm: {}",
                            crate::i18n::text(
                                "cannot open a window to restore; saving is paused",
                                "не удалось открыть окно для восстановления; сохранение приостановлено"
                            )
                        );
                        break;
                    }
                    if let Some(next) = next {
                        if let Err(err) = next.terminal.borrow_mut().restore_window(saved) {
                            SAVE_BLOCKED.with(|blocked| blocked.set(true));
                            eprintln!(
                                "korterm: {}: {err}",
                                crate::i18n::text(
                                    "cannot restore window",
                                    "не удалось восстановить окно"
                                )
                            );
                        }
                        next.terminal.borrow_mut().ensure_live_fallback();
                        next.refresh();
                    }
                }
            });
        }
    }
}

/// `[user@]host[:port][ via jump]` of a saved host, as the connection will use it.
fn real_target(host: &korterm_ssh::Host) -> String {
    let mut text = String::new();
    if let Some(user) = &host.user {
        text.push_str(user);
        text.push('@');
    }
    text.push_str(&host.host);
    if let Some(port) = host.port {
        text.push_str(&format!(":{port}"));
    }
    if let Some(jump) = &host.jump {
        text.push_str(&format!(" {} {jump}", crate::i18n::text("via", "через")));
    }
    text
}

impl Ui {
    pub(super) fn refresh_restored_tabs(&self) {
        request_save(self);
        let key = self.window.as_ptr() as usize;
        let t = self.terminal.borrow();
        let mut targets = Vec::new();
        for area in t.group_areas() {
            if let Some((tabs, active)) = t.tabs_of(area.id) {
                if let Some(tab) = tabs.get(active).filter(|tab| tab.pending_ssh.is_some()) {
                    targets.push((
                        t.current_id(),
                        area.id,
                        tab.id,
                        tab.pending_ssh.clone().unwrap(),
                        tab.ssh_host.as_ref().map(real_target),
                        area.panes,
                    ));
                }
            }
        }
        let scale = t.scale;
        drop(t);
        let signature = format!("{targets:?}|{scale}");
        CONTROLS.with(|controls| {
            let mut controls = controls.borrow_mut();
            let old = controls.entry(key).or_insert_with(|| RestoreControls {
                signature: String::new(),
                widgets: Vec::new(),
            });
            if old.signature == signature {
                return;
            }
            for widget in old.widgets.drain(..) {
                self.chrome.rows_layer.remove_overlay(&widget);
            }
            old.signature = signature;
            for (workspace, group, tab_id, destination, target, rect) in targets {
                let column = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
                column.set_halign(gtk4::Align::Start);
                column.set_valign(gtk4::Align::Start);
                column.set_margin_start((rect.x / scale).round() as i32);
                column.set_margin_top((rect.y / scale).round() as i32);
                column.set_size_request(
                    (rect.w / scale).max(1.0) as i32,
                    (rect.h / scale).max(1.0) as i32,
                );
                let inner = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
                inner.set_halign(gtk4::Align::Center);
                inner.set_valign(gtk4::Align::Center);
                inner.set_vexpand(true);
                // The connection uses the saved host, so its real address is shown, not only the alias.
                let text = match &target {
                    Some(target) if *target != destination => {
                        format!("SSH: {destination} ({target})")
                    }
                    _ => format!("SSH: {destination}"),
                };
                let label = gtk4::Label::new(Some(&text));
                label.set_wrap(true);
                inner.append(&label);
                inner.append(&gtk4::Label::new(Some(crate::i18n::text(
                    "Restored session — not connected",
                    "Восстановленный сеанс — не подключён",
                ))));
                let button = gtk4::Button::with_label(crate::i18n::text("Connect", "Подключиться"));
                button.set_halign(gtk4::Align::Center);
                let weak = self.this.clone();
                button.connect_clicked(move |button| {
                    button.set_sensitive(false);
                    if let Some(ui) = weak.upgrade() {
                        // A refusal before the connection starts leaves the button usable.
                        if !ui.connect_restored_tab(workspace, group, tab_id) {
                            button.set_sensitive(true);
                        }
                    }
                });
                inner.append(&button);
                column.append(&inner);
                self.chrome.rows_layer.add_overlay(&column);
                old.widgets.push(column.upcast());
            }
        });
    }

    fn connect_restored_tab(&self, workspace: usize, group: usize, tab_id: u64) -> bool {
        let (destination, saved_host) = {
            let t = self.terminal.borrow();
            let Some(tab) = t
                .tabs_of_ws(workspace, group)
                .and_then(|tabs| tabs.iter().find(|tab| tab.id == tab_id))
            else {
                return false;
            };
            let Some(destination) = tab.pending_ssh.clone() else {
                return false;
            };
            (destination, tab.ssh_host.clone())
        };
        if !valid_destination(&destination) {
            return false;
        }
        let paths = settings::config_dir()
            .zip(std::env::var_os("HOME").map(PathBuf::from))
            .map(|(config, home)| korterm_ssh::store::Paths::new(&config, &home));
        let entry = paths
            .as_ref()
            .and_then(|paths| korterm_ssh::store::Inventory::load(paths).ok())
            .and_then(|inventory| inventory.find(&destination).cloned());
        let host = entry
            .as_ref()
            .map(|entry| entry.host.clone())
            .or(saved_host);
        let command = if entry.is_some() {
            (
                "ssh".to_string(),
                vec!["--".to_string(), destination.clone()],
            )
        } else if let Some(host) = &host {
            if let Err(err) = host.validate() {
                eprintln!(
                    "korterm: {}: {err}",
                    crate::i18n::text("cannot reconnect", "не удалось переподключиться")
                );
                return false;
            }
            host.command()
        } else {
            (
                "ssh".to_string(),
                vec!["--".to_string(), destination.clone()],
            )
        };
        let weak = self.this.clone();
        glib::spawn_future_local(async move {
            let resolved = if entry.is_some() {
                resolve_destination(&destination).await
            } else {
                None
            };
            let secret = match (&paths, entry.as_ref().and_then(|entry| entry.password)) {
                (Some(paths), Some(kept)) => {
                    match passwords::lookup(paths, &destination, kept).await {
                        Ok(secret) => secret,
                        Err(err) => {
                            eprintln!(
                                "korterm: {}: {err}",
                                crate::i18n::text(
                                    "cannot read saved SSH password",
                                    "не удалось прочитать сохранённый пароль SSH"
                                )
                            );
                            None
                        }
                    }
                }
                _ => None,
            };
            let Some(ui) = weak.upgrade() else { return };
            let mut t = ui.terminal.borrow_mut();
            // A tab can move while the keyring is open. Find it by its stable identity again.
            let target = t
                .all_group_tabs()
                .into_iter()
                .find_map(|(ws, group, tabs)| {
                    tabs.iter()
                        .any(|tab| {
                            tab.id == tab_id && tab.pending_ssh.as_deref() == Some(&destination)
                        })
                        .then_some((ws, group))
                });
            let Some((ws, group)) = target else { return };
            let mut options = t.session_options.clone();
            options.shell = Some(command);
            options.working_directory = None;
            let session = match Session::spawn(options) {
                Ok(session) => session,
                Err(err) => {
                    eprintln!(
                        "korterm: {}: {err}",
                        crate::i18n::text(
                            "cannot reconnect SSH",
                            "не удалось переподключиться по SSH"
                        )
                    );
                    drop(t);
                    CONTROLS.with(|controls| {
                        if let Some(control) = controls
                            .borrow_mut()
                            .get_mut(&(ui.window.as_ptr() as usize))
                        {
                            control.signature.clear();
                        }
                    });
                    ui.refresh();
                    return;
                }
            };
            let points = t.default_points;
            let tab = t
                .tabs_of_ws_mut(ws, group)
                .unwrap()
                .iter_mut()
                .find(|tab| tab.id == tab_id)
                .unwrap();
            tab.panes = vec![Pane::new(0, session, points)];
            tab.layout = layout::Node::leaf(0);
            tab.active_pane = 0;
            tab.next_pane = 1;
            tab.pending_ssh = None;
            tab.playback = false;
            if let Some(host) = &host {
                tab.ssh_host = Some(host.clone());
                let user = resolved
                    .as_ref()
                    .and_then(|r| r.user.clone())
                    .or_else(|| host.user.clone())
                    .unwrap_or_else(tab_title::local_user);
                let address = resolved
                    .as_ref()
                    .and_then(|r| r.host.clone())
                    .unwrap_or_else(|| host.host.clone());
                let through_proxy = resolved
                    .as_ref()
                    .map_or(host.jump.is_some(), |r| r.through_proxy);
                tab.ssh = Some(format!("{user}@{address}"));
                tab.password = secret.map(|secret| {
                    passwords::PendingPassword::new(secret, 0, &user, &address, through_proxy)
                });
                tab.identity_passphrase = entry
                    .as_ref()
                    .and_then(|e| e.identity_passphrase.clone())
                    .filter(|binding| {
                        host.identity_file
                            .as_deref()
                            .and_then(passwords::normalize_identity_path)
                            .is_some_and(|path| path == binding.identity_file)
                    })
                    .map(|binding| {
                        passwords::PendingIdentityPassphrase::new(
                            &host.name,
                            binding.identity_file,
                            0,
                        )
                    });
            }
            tab.ssh_alias = Some(destination);
            tab.ssh_pinned = true;
            fit_grid(&mut t);
            drop(t);
            ui.refresh();
        });
        true
    }
}

impl Ui {
    /// Starts the ssh of a pane that ended (see `Pane::exited`) once more, in the same pane.
    /// Only the tab's first pane is held open, so this reconnects the host the tab was opened with.
    pub(super) fn reconnect_exited_pane(&self, group: usize, tab_index: usize, pane_id: usize) {
        let (tab_id, host) = {
            let t = self.terminal.borrow();
            let Some(tab) = t
                .tabs_of_ws(t.current_id(), group)
                .and_then(|tabs| tabs.get(tab_index))
            else {
                return;
            };
            if !tab
                .panes
                .iter()
                .any(|p| p.id == pane_id && p.exited.is_some())
            {
                return;
            }
            let Some(host) = tab.ssh_host.clone() else {
                return;
            };
            (tab.id, host)
        };
        let paths = settings::config_dir()
            .zip(std::env::var_os("HOME").map(PathBuf::from))
            .map(|(config, home)| korterm_ssh::store::Paths::new(&config, &home));
        let entry = paths
            .as_ref()
            .and_then(|paths| korterm_ssh::store::Inventory::load(paths).ok())
            .and_then(|inventory| inventory.find(&host.name).cloned());
        let (active_host, from_config, kept) = match entry {
            Some(entry) => (entry.host, true, entry.password),
            None => (host, false, None),
        };
        if let Err(err) = active_host.validate() {
            eprintln!(
                "korterm: {}: {err}",
                crate::i18n::text("cannot reconnect", "не удалось переподключиться")
            );
            return;
        }
        let command = if from_config {
            if let Err(err) = korterm_ssh::ssh_config::check_alias(&active_host.name) {
                eprintln!(
                    "korterm: {}: {err}",
                    crate::i18n::text("cannot reconnect", "не удалось переподключиться")
                );
                return;
            }
            active_host.alias_command()
        } else {
            active_host.command()
        };
        let weak = self.this.clone();
        glib::spawn_future_local(async move {
            let resolved = if from_config {
                resolve_destination(&active_host.name).await
            } else {
                None
            };
            let secret = match (&paths, kept) {
                (Some(paths), Some(kept)) => {
                    match passwords::lookup(paths, &active_host.name, kept).await {
                        Ok(secret) => secret,
                        Err(err) => {
                            eprintln!(
                                "korterm: {}: {err}",
                                crate::i18n::text(
                                    "cannot read saved SSH password",
                                    "не удалось прочитать сохранённый пароль SSH"
                                )
                            );
                            None
                        }
                    }
                }
                _ => None,
            };
            let Some(ui) = weak.upgrade() else { return };
            let mut t = ui.terminal.borrow_mut();
            // The tab can move or close while the keyring is open: find it by its identity.
            let target = t
                .all_group_tabs()
                .into_iter()
                .find_map(|(ws, group, tabs)| {
                    tabs.iter()
                        .any(|tab| {
                            tab.id == tab_id
                                && tab
                                    .panes
                                    .iter()
                                    .any(|p| p.id == pane_id && p.exited.is_some())
                        })
                        .then_some((ws, group))
                });
            let Some((ws, group)) = target else { return };
            let mut options = t.session_options.clone();
            options.shell = Some(command);
            options.working_directory = None;
            let session = match Session::spawn(options) {
                Ok(session) => session,
                Err(err) => {
                    eprintln!(
                        "korterm: {}: {err}",
                        crate::i18n::text(
                            "cannot reconnect SSH",
                            "не удалось переподключиться по SSH"
                        )
                    );
                    return;
                }
            };
            let user = resolved
                .as_ref()
                .and_then(|r| r.user.clone())
                .or_else(|| active_host.user.clone())
                .unwrap_or_else(tab_title::local_user);
            let address = resolved
                .as_ref()
                .and_then(|r| r.host.clone())
                .unwrap_or_else(|| active_host.host.clone());
            // When reconnecting via an ~/.ssh/config alias, fail closed to `through_proxy = true`
            // if `ssh -G` fails so a proxy/jump prompt cannot receive the destination password.
            let through_proxy = if from_config {
                resolved.as_ref().is_none_or(|r| r.through_proxy)
            } else {
                active_host.jump.is_some()
            };
            let Some(tab) = t
                .tabs_of_ws_mut(ws, group)
                .and_then(|tabs| tabs.iter_mut().find(|tab| tab.id == tab_id))
            else {
                return;
            };
            let Some(pane) = tab.panes.iter_mut().find(|p| p.id == pane_id) else {
                return;
            };
            // The old pane's recording ended with its exit; the new session starts its own.
            let points = pane.points;
            *pane = Pane::new(pane_id, session, points);
            if pane_id == 0 {
                tab.ssh_pinned = true;
                tab.ssh = Some(format!("{user}@{address}"));
                tab.ssh_host = Some(active_host.clone());
            }
            tab.password = secret.map(|secret| {
                passwords::PendingPassword::new(secret, pane_id, &user, &address, through_proxy)
            });
            tab.identity_passphrase = None;
            fit_grid(&mut t);
            drop(t);
            ui.refresh();
        });
    }
}

async fn resolve_destination(name: &str) -> Option<korterm_ssh::Resolved> {
    let process = gio::Subprocess::newv(
        &[
            std::ffi::OsStr::new("ssh"),
            std::ffi::OsStr::new("-G"),
            std::ffi::OsStr::new("--"),
            std::ffi::OsStr::new(name),
        ],
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
    .ok()?;
    let (output, _) = process.communicate_utf8_future(None::<String>).await.ok()?;
    process
        .is_successful()
        .then(|| korterm_ssh::parse_ssh_g(output.as_deref().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved_tab() -> SavedTab {
        SavedTab {
            title: Some("Production".into()),
            directory: None,
            accent: Some("#88c0d0".into()),
            ssh: Some("root@example.org".into()),
            alias: Some("production".into()),
            host: None,
            ssh_group: Some("Servers".into()),
            stack: Some(SavedStack {
                key: 7,
                name: "Servers".into(),
                color: "#88c0d0".into(),
                ssh_group: Some("Servers".into()),
            }),
        }
    }

    fn state() -> SavedState {
        SavedState {
            version: VERSION,
            windows: vec![SavedWindow {
                current: 0,
                workspaces: vec![SavedWorkspace {
                    name: Some("Work".into()),
                    focus: 0,
                    arrangement: SavedLayout::Leaf(0),
                    areas: vec![SavedArea {
                        id: 0,
                        active: 0,
                        tabs: vec![saved_tab(), saved_tab()],
                    }],
                }],
            }],
        }
    }

    #[test]
    fn schema_roundtrip_preserves_group_and_connection_description() {
        let original = state();
        let yaml = serde_yaml_ng::to_string(&original).unwrap();
        let restored: SavedState = serde_yaml_ng::from_str(&yaml).unwrap();
        assert!(restored.validate().is_ok());
        assert_eq!(
            restored.windows[0].workspaces[0].name.as_deref(),
            Some("Work")
        );
        let tab = &restored.windows[0].workspaces[0].areas[0].tabs[0];
        assert_eq!(tab.alias.as_deref(), Some("production"));
        assert_eq!(tab.stack.as_ref().unwrap().color, "#88c0d0");
        assert!(!yaml.contains("password"));
        assert!(!yaml.contains("command"));
        assert!(!yaml.contains("output"));
    }

    #[test]
    fn restored_ssh_has_no_child_or_live_input_even_with_a_profile_command() {
        let options = SessionOptions {
            shell: Some(("/program-that-must-never-run".into(), Vec::new())),
            ..Default::default()
        };
        let (session, pending) = start_saved_session(options, &saved_tab()).unwrap();
        assert!(session.is_replay());
        assert_eq!(pending.as_deref(), Some("production"));
        assert!(session.ssh_destination().is_none());
        session.write(b"must not reach a shell".as_slice());
        assert!(session
            .try_events()
            .iter()
            .all(|event| !matches!(event, SessionEvent::ChildExit(_))));
    }

    #[test]
    fn bootstrap_for_restored_windows_never_starts_the_profile_command() {
        let options = SessionOptions {
            shell: Some(("/ssh-command-that-must-not-run".into(), Vec::new())),
            ..Default::default()
        };
        let session = session_before_restore(options, true).unwrap();
        assert!(session.is_replay());
        assert!(session.ssh_destination().is_none());
    }

    #[test]
    fn an_inaccessible_snapshot_requires_a_bootstrap_placeholder() {
        assert!(presence_needs_placeholder(Ok(true)));
        assert!(!presence_needs_placeholder(Ok(false)));
        let inaccessible = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(presence_needs_placeholder(Err(inaccessible)));
    }

    #[test]
    fn invalid_versions_and_active_indices_are_rejected() {
        let mut value = state();
        value.version += 1;
        assert!(value.validate().is_err());
        value.version = VERSION;
        value.windows[0].current = 1;
        assert!(value.validate().is_err());
        value.windows[0].current = 0;
        value.windows[0].workspaces[0].areas[0].active = 2;
        assert!(value.validate().is_err());
    }

    #[test]
    fn saving_checks_the_same_window_and_session_limits_as_loading() {
        let mut value = state();
        value.windows = vec![value.windows[0].clone(); MAX_WINDOWS + 1];
        assert!(value.validate().is_err());
        let mut value = state();
        value.windows[0].workspaces =
            vec![value.windows[0].workspaces[0].clone(); MAX_WORKSPACES + 1];
        assert!(value.validate().is_err());
    }

    #[test]
    fn merged_areas_can_restore_more_than_the_new_tab_limit() {
        let mut value = state();
        value.windows[0].workspaces[0].areas[0].tabs = vec![saved_tab(); MAX_TABS + 1];
        assert!(value.validate().is_ok());
    }

    #[test]
    fn mismatched_or_duplicate_layout_leaves_are_rejected() {
        let mut value = state();
        value.windows[0].workspaces[0].arrangement = SavedLayout::Leaf(1);
        assert!(value.validate().is_err());
        value.windows[0].workspaces[0].arrangement = SavedLayout::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(SavedLayout::Leaf(0)),
            second: Box::new(SavedLayout::Leaf(0)),
        };
        assert!(value.validate().is_err());
    }

    #[test]
    fn invalid_split_ratios_are_rejected() {
        for ratio in [f32::NAN, f32::INFINITY, 0.0, 1.0, -0.5] {
            let layout = SavedLayout::Split {
                vertical: true,
                ratio,
                first: Box::new(SavedLayout::Leaf(0)),
                second: Box::new(SavedLayout::Leaf(1)),
            };
            assert!(layout.restore(0).is_none());
        }
    }

    #[test]
    fn unsafe_destinations_and_colors_are_rejected() {
        for destination in [
            "-oProxyCommand=bad",
            "host;command",
            "host\n",
            "",
            "user@$(command)",
        ] {
            assert!(!valid_destination(destination));
            let mut value = state();
            value.windows[0].workspaces[0].areas[0].tabs[0].alias = Some(destination.into());
            assert!(value.validate().is_err());
        }
        for color in ["red", "#123", "#ffffff;", "#gggggg"] {
            assert!(!valid_color(color));
        }
        for destination in [
            "production",
            "root@example.org",
            "[2001:db8::1]",
            "host.domain",
        ] {
            assert!(valid_destination(destination));
        }
    }

    #[test]
    fn session_files_cannot_supply_commands_or_passwords() {
        let yaml = serde_yaml_ng::to_string(&saved_tab()).unwrap();
        for field in ["password", "command", "shell", "output"] {
            let injected = format!("{yaml}{field}: unexpected\n");
            assert!(serde_yaml_ng::from_str::<SavedTab>(&injected).is_err());
        }
    }

    #[test]
    fn quick_connection_preserves_port_jump_and_identity() {
        let mut value = state();
        value.windows[0].workspaces[0].areas[0].tabs[0].host = Some(korterm_ssh::Host {
            name: "quick".into(),
            host: "example.org".into(),
            user: Some("alice".into()),
            port: Some(2222),
            jump: Some("bastion".into()),
            identity_file: Some("/home/alice/.ssh/id_ed25519".into()),
            ..Default::default()
        });
        let yaml = serde_yaml_ng::to_string(&value).unwrap();
        let restored: SavedState = serde_yaml_ng::from_str(&yaml).unwrap();
        assert!(restored.validate().is_ok());
        let host = restored.windows[0].workspaces[0].areas[0].tabs[0]
            .host
            .as_ref()
            .unwrap();
        assert_eq!(host.port, Some(2222));
        assert_eq!(host.jump.as_deref(), Some("bastion"));
        assert_eq!(
            host.identity_file.as_deref(),
            Some(std::path::Path::new("/home/alice/.ssh/id_ed25519"))
        );
    }

    #[test]
    fn explicit_cli_profile_does_not_overwrite_or_delete_saved_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tab-sessions.yaml");
        let original = "preserved-session\n";
        std::fs::write(&path, original).unwrap();

        persist_windows_to_path(&path, true, false, Vec::new());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        persist_windows_to_path(&path, true, true, vec![state().windows.remove(0)]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}
