//! Keyboard shortcuts: the actions the terminal performs, their default keys, and the
//! lookup from a key press to an action. The keys come from the config's `shortcuts:`
//! section, which overrides the defaults action by action.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use gtk4::gdk::{Key, ModifierType};

pub(crate) const DEFAULT_TOGGLE_HOSTS: &str = "F3";
pub(crate) const DEFAULT_QUICK_COMMANDS_LIST: &str = "F2";

/// Something a shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    FocusTab1,
    FocusTab2,
    FocusTab3,
    FocusTab4,
    FocusTab5,
    FocusTab6,
    FocusTab7,
    FocusTab8,
    FocusTab9,
    FocusSession1,
    FocusSession2,
    FocusSession3,
    FocusSession4,
    FocusSession5,
    FocusSession6,
    FocusSession7,
    FocusSession8,
    FocusSession9,
    NextSession,
    PreviousSession,
    SplitSide,
    SplitStack,
    ClosePane,
    FocusPaneUp,
    FocusPaneDown,
    FocusPaneLeft,
    FocusPaneRight,
    FocusGroupUp,
    FocusGroupDown,
    FocusGroupLeft,
    FocusGroupRight,
    NextSplit,
    PreviousSplit,
    ToggleZoom,
    Copy,
    Paste,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ScrollPageUp,
    ScrollPageDown,
    ClearScrollback,
    NewWindow,
    Find,
    FindNext,
    FindPrevious,

    ToggleHosts,
    ToggleQuickBar,
    QuickCommandsList,
    RecordTab,
    ToggleAiPanel,
    About,
}

/// An action with its stable config name, localized label and default accelerators.
type ActionEntry = (Action, &'static str, &'static str, &'static [&'static str]);

/// Every action: its variant, its stable config name, its localized label, and its default
/// accelerators in GTK syntax (none: the action has no key until the user gives it one). A
/// user's value replaces all defaults of the action.
pub static ACTIONS: LazyLock<Vec<ActionEntry>> = LazyLock::new(|| {
    vec![
        (
            Action::NewTab,
            "new-tab",
            crate::i18n::text("New tab", "Новая вкладка"),
            &["<Primary><Shift>t"],
        ),
        (
            Action::CloseTab,
            "close-tab",
            crate::i18n::text("Close tab", "Закрыть вкладку"),
            &["<Primary><Shift>w"],
        ),
        (
            Action::NextTab,
            "next-tab",
            crate::i18n::text("Next tab", "Следующая вкладка"),
            &["<Primary>Page_Down"],
        ),
        (
            Action::PreviousTab,
            "previous-tab",
            crate::i18n::text("Previous tab", "Предыдущая вкладка"),
            &["<Primary>Page_Up"],
        ),
        (
            Action::FocusTab1,
            "focus-tab-1",
            crate::i18n::text("Focus tab 1", "Вкладка 1"),
            &["<Alt>1"],
        ),
        (
            Action::FocusTab2,
            "focus-tab-2",
            crate::i18n::text("Focus tab 2", "Вкладка 2"),
            &["<Alt>2"],
        ),
        (
            Action::FocusTab3,
            "focus-tab-3",
            crate::i18n::text("Focus tab 3", "Вкладка 3"),
            &["<Alt>3"],
        ),
        (
            Action::FocusTab4,
            "focus-tab-4",
            crate::i18n::text("Focus tab 4", "Вкладка 4"),
            &["<Alt>4"],
        ),
        (
            Action::FocusTab5,
            "focus-tab-5",
            crate::i18n::text("Focus tab 5", "Вкладка 5"),
            &["<Alt>5"],
        ),
        (
            Action::FocusTab6,
            "focus-tab-6",
            crate::i18n::text("Focus tab 6", "Вкладка 6"),
            &["<Alt>6"],
        ),
        (
            Action::FocusTab7,
            "focus-tab-7",
            crate::i18n::text("Focus tab 7", "Вкладка 7"),
            &["<Alt>7"],
        ),
        (
            Action::FocusTab8,
            "focus-tab-8",
            crate::i18n::text("Focus tab 8", "Вкладка 8"),
            &["<Alt>8"],
        ),
        (
            Action::FocusTab9,
            "focus-tab-9",
            crate::i18n::text("Focus tab 9", "Вкладка 9"),
            &["<Alt>9"],
        ),
        (
            Action::FocusSession1,
            "focus-session-1",
            crate::i18n::text("Focus session 1", "Сеанс 1"),
            &["<Primary><Alt>1"],
        ),
        (
            Action::FocusSession2,
            "focus-session-2",
            crate::i18n::text("Focus session 2", "Сеанс 2"),
            &["<Primary><Alt>2"],
        ),
        (
            Action::FocusSession3,
            "focus-session-3",
            crate::i18n::text("Focus session 3", "Сеанс 3"),
            &["<Primary><Alt>3"],
        ),
        (
            Action::FocusSession4,
            "focus-session-4",
            crate::i18n::text("Focus session 4", "Сеанс 4"),
            &["<Primary><Alt>4"],
        ),
        (
            Action::FocusSession5,
            "focus-session-5",
            crate::i18n::text("Focus session 5", "Сеанс 5"),
            &["<Primary><Alt>5"],
        ),
        (
            Action::FocusSession6,
            "focus-session-6",
            crate::i18n::text("Focus session 6", "Сеанс 6"),
            &["<Primary><Alt>6"],
        ),
        (
            Action::FocusSession7,
            "focus-session-7",
            crate::i18n::text("Focus session 7", "Сеанс 7"),
            &["<Primary><Alt>7"],
        ),
        (
            Action::FocusSession8,
            "focus-session-8",
            crate::i18n::text("Focus session 8", "Сеанс 8"),
            &["<Primary><Alt>8"],
        ),
        (
            Action::FocusSession9,
            "focus-session-9",
            crate::i18n::text("Focus session 9", "Сеанс 9"),
            &["<Primary><Alt>9"],
        ),
        (
            Action::NextSession,
            "next-session",
            crate::i18n::text("Next session", "Следующий сеанс"),
            &["<Primary><Shift>Tab"],
        ),
        (
            Action::PreviousSession,
            "previous-session",
            crate::i18n::text("Previous session", "Предыдущий сеанс"),
            &[],
        ),
        (
            Action::SplitSide,
            "split-side",
            crate::i18n::text("Split side by side", "Разделить по горизонтали"),
            &["<Primary><Shift>e"],
        ),
        (
            Action::SplitStack,
            "split-stack",
            crate::i18n::text("Split one above the other", "Разделить по вертикали"),
            &["<Primary><Shift>o"],
        ),
        (
            Action::ClosePane,
            "close-pane",
            crate::i18n::text("Close pane", "Закрыть панель"),
            &["<Primary><Shift>x"],
        ),
        (
            Action::FocusPaneUp,
            "focus-pane-up",
            crate::i18n::text(
                "Focus pane or group above",
                "Фокус на панель или группу выше",
            ),
            &["<Primary><Alt>Up"],
        ),
        (
            Action::FocusPaneDown,
            "focus-pane-down",
            crate::i18n::text(
                "Focus pane or group below",
                "Фокус на панель или группу ниже",
            ),
            &["<Primary><Alt>Down"],
        ),
        (
            Action::FocusPaneLeft,
            "focus-pane-left",
            crate::i18n::text(
                "Focus pane or group left",
                "Фокус на панель или группу слева",
            ),
            &["<Primary><Alt>Left"],
        ),
        (
            Action::FocusPaneRight,
            "focus-pane-right",
            crate::i18n::text(
                "Focus pane or group right",
                "Фокус на панель или группу справа",
            ),
            &["<Primary><Alt>Right"],
        ),
        (
            Action::FocusGroupUp,
            "focus-group-up",
            crate::i18n::text("Focus tab group above", "Группа вкладок выше"),
            &[],
        ),
        (
            Action::FocusGroupDown,
            "focus-group-down",
            crate::i18n::text("Focus tab group below", "Группа вкладок ниже"),
            &[],
        ),
        (
            Action::FocusGroupLeft,
            "focus-group-left",
            crate::i18n::text("Focus tab group left", "Группа вкладок слева"),
            &[],
        ),
        (
            Action::FocusGroupRight,
            "focus-group-right",
            crate::i18n::text("Focus tab group right", "Группа вкладок справа"),
            &[],
        ),
        (
            Action::NextSplit,
            "next-split",
            crate::i18n::text("Next split", "Следующий сплит"),
            &["<Primary>Tab"],
        ),
        (
            Action::PreviousSplit,
            "previous-split",
            crate::i18n::text("Previous split", "Предыдущий сплит"),
            &[],
        ),
        (
            Action::ToggleZoom,
            "toggle-zoom",
            crate::i18n::text(
                "Maximize or restore terminal",
                "Развернуть или восстановить терминал",
            ),
            &["<Primary><Shift>z"],
        ),
        (
            Action::Copy,
            "copy",
            crate::i18n::text("Copy", "Копировать"),
            &["<Primary><Shift>c"],
        ),
        (
            Action::Paste,
            "paste",
            crate::i18n::text("Paste", "Вставить"),
            &["<Primary><Shift>v"],
        ),
        (
            Action::ZoomIn,
            "zoom-in",
            crate::i18n::text("Zoom in", "Увеличить масштаб"),
            &["<Primary>equal", "<Primary>plus"],
        ),
        (
            Action::ZoomOut,
            "zoom-out",
            crate::i18n::text("Zoom out", "Уменьшить масштаб"),
            &["<Primary>minus"],
        ),
        (
            Action::ZoomReset,
            "zoom-reset",
            crate::i18n::text("Reset zoom", "Сбросить масштаб"),
            &["<Primary>0"],
        ),
        (
            Action::ScrollPageUp,
            "scroll-page-up",
            crate::i18n::text("Scroll one page up", "Прокрутить на страницу вверх"),
            &["<Shift>Page_Up"],
        ),
        (
            Action::ScrollPageDown,
            "scroll-page-down",
            crate::i18n::text("Scroll one page down", "Прокрутить на страницу вниз"),
            &["<Shift>Page_Down"],
        ),
        (
            Action::ClearScrollback,
            "clear-scrollback",
            crate::i18n::text("Clear scrollback", "Очистить историю"),
            &["<Primary><Shift>k"],
        ),
        (
            Action::NewWindow,
            "new-window",
            crate::i18n::text("New window", "Новое окно"),
            &["<Primary><Shift>n"],
        ),
        (
            Action::Find,
            "find",
            crate::i18n::text("Find in terminal", "Поиск в терминале"),
            &["<Primary><Shift>f"],
        ),
        (
            Action::FindNext,
            "find-next",
            crate::i18n::text("Next match", "Следующее совпадение"),
            &["<Primary>g"],
        ),
        (
            Action::FindPrevious,
            "find-previous",
            crate::i18n::text("Previous match", "Предыдущее совпадение"),
            &["<Primary><Shift>g"],
        ),
        (
            Action::ToggleHosts,
            "toggle-hosts",
            crate::i18n::text("Show or hide the SSH hosts", "Показать или скрыть SSH-узлы"),
            &[DEFAULT_TOGGLE_HOSTS],
        ),
        // No default key here; leave remaining F-keys to terminal applications.
        (
            Action::ToggleQuickBar,
            "toggle-quick-bar",
            crate::i18n::text(
                "Show or hide the quick commands",
                "Показать или скрыть быстрые команды",
            ),
            &[],
        ),
        (
            Action::QuickCommandsList,
            "quick-commands-list",
            crate::i18n::text("List quick commands", "Список быстрых команд"),
            &[DEFAULT_QUICK_COMMANDS_LIST],
        ),
        (
            Action::RecordTab,
            "record-tab",
            crate::i18n::text(
                "Start or stop recording the tab",
                "Начать или остановить запись вкладки",
            ),
            &[],
        ),
        (
            Action::ToggleAiPanel,
            "toggle-ai-panel",
            crate::i18n::text(
                "Show or hide the AI assistant",
                "Показать или скрыть AI-помощника",
            ),
            &["F4"],
        ),
        (
            Action::About,
            "about",
            crate::i18n::text("About Korvus Terminal", "О Korvus Terminal"),
            &[],
        ),
    ]
});

/// The accelerators an action has: the user's one (alone, replacing the defaults), none when the
/// user's is empty (the shortcut is turned off), or the defaults.
fn accelerators_of<'a>(
    overrides: &'a BTreeMap<String, String>,
    name: &str,
    defaults: &'a [&'a str],
) -> Vec<&'a str> {
    match overrides.get(name) {
        Some(custom) if custom.is_empty() => Vec::new(),
        Some(custom) => vec![custom.as_str()],
        None => defaults.to_vec(),
    }
}

/// Whether `key` is F1 to F12 (including keypad F1 to F4): a key that may be a shortcut by itself.
pub fn is_function_key(key: Key) -> bool {
    matches!(
        key,
        Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12
            | Key::KP_F1
            | Key::KP_F2
            | Key::KP_F3
            | Key::KP_F4
    )
}

/// Whether `accelerator` uses F1 to F12 (with or without modifiers).
pub fn is_function_key_accelerator(accelerator: &str) -> bool {
    gtk4::accelerator_parse(accelerator).is_some_and(|(key, _)| is_function_key(key))
}

/// Whether `name` is the config name of an action.
pub fn is_action_name(name: &str) -> bool {
    ACTIONS.iter().any(|(_, action, _, _)| *action == name)
}

/// The key bindings in effect: every accelerator resolved to a key and modifiers.
pub struct Bindings {
    entries: Vec<(Action, Key, ModifierType)>,
    ignore_function_keys: bool,
}

fn normalize_key_and_mods(key: Key, state: ModifierType) -> (Key, ModifierType) {
    let mods = shortcut_modifiers(state);
    if key == Key::ISO_Left_Tab {
        (Key::Tab, mods | ModifierType::SHIFT_MASK)
    } else {
        (key.to_lower(), mods)
    }
}

impl Bindings {
    /// Builds the bindings from the defaults and the user's overrides. An accelerator GTK
    /// does not understand is reported and skipped.
    pub fn from_settings(overrides: &BTreeMap<String, String>, ignore_function_keys: bool) -> Self {
        let mut entries = Vec::new();
        // Explicit bindings must win over newly introduced defaults, including F4.
        let mut actions: Vec<_> = ACTIONS.iter().collect();
        actions.sort_by_key(|(_, name, _, _)| !overrides.contains_key(*name));
        for (action, name, _, defaults) in actions {
            for accelerator in accelerators_of(overrides, name, defaults) {
                match gtk4::accelerator_parse(accelerator) {
                    Some((key, mods)) => {
                        let (key, mods) = normalize_key_and_mods(key, mods);
                        entries.push((*action, key, mods));
                    }
                    None => eprintln!(
                        "korterm: {} {accelerator:?} {} {name}",
                        crate::i18n::text("unknown shortcut", "неизвестное сочетание клавиш"),
                        crate::i18n::text("for", "для")
                    ),
                }
            }
        }
        Self {
            entries,
            ignore_function_keys,
        }
    }

    /// The action bound to a key press, if any. `key` is the Latin key of the press (see
    /// `input::latin_keyval`). Lock keys and other non-modifier bits are ignored, and letters
    /// match in either case.
    pub fn lookup(&self, key: Key, state: ModifierType) -> Option<Action> {
        if self.ignore_function_keys && is_function_key(key) {
            return None;
        }
        let (key, mods) = normalize_key_and_mods(key, state);
        // An exact match wins. Otherwise only tolerate an added Shift for shifted punctuation
        // such as Ctrl+Shift+= producing '+' for "<Primary>plus", so extra modifiers never
        // leak e.g. a disabled "<Primary><Alt>1" into "<Alt>1".
        let exact = self
            .entries
            .iter()
            .find(|(_, bound, bound_mods)| *bound == key && *bound_mods == mods);
        let found = exact.or_else(|| {
            self.entries.iter().find(|(_, bound, bound_mods)| {
                *bound == key
                    && !bound_mods.is_empty()
                    && !bound_mods.contains(ModifierType::SHIFT_MASK)
                    && mods == (*bound_mods | ModifierType::SHIFT_MASK)
                    && bound.to_unicode().is_some_and(|c| c.is_ascii_punctuation())
            })
        });
        found.map(|(action, _, _)| *action)
    }
}

/// A readable label for an accelerator, such as `Ctrl+Shift+T`.
pub fn label_for(accelerator: &str) -> String {
    if accelerator.is_empty() {
        return crate::i18n::text("Disabled", "Отключено").to_string();
    }
    match gtk4::accelerator_parse(accelerator) {
        Some((key, mods)) => gtk4::accelerator_get_label(key, mods).to_string(),
        None => accelerator.to_string(),
    }
}

/// The accelerator GTK writes for a key press with these modifiers.
pub fn accelerator_for(key: Key, state: ModifierType) -> String {
    let (key, mods) = normalize_key_and_mods(key, state);
    gtk4::accelerator_name(key, mods).to_string()
}

fn shortcut_modifiers(state: ModifierType) -> ModifierType {
    state
        & (ModifierType::SHIFT_MASK
            | ModifierType::CONTROL_MASK
            | ModifierType::ALT_MASK
            | ModifierType::SUPER_MASK
            | ModifierType::HYPER_MASK
            | ModifierType::META_MASK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_of(action: Action) -> &'static str {
        ACTIONS
            .iter()
            .find(|(a, _, _, _)| *a == action)
            .map(|(_, _, _, defaults)| defaults[0])
            .unwrap()
    }

    #[test]
    fn f3_is_default_for_host_list_and_about_has_no_default() {
        assert_eq!(default_of(Action::ToggleHosts), "F3");
        let about_defaults = ACTIONS
            .iter()
            .find(|(a, _, _, _)| *a == Action::About)
            .map(|(_, _, _, defaults)| *defaults)
            .unwrap();
        assert!(about_defaults.is_empty());
        let bindings = Bindings {
            entries: vec![
                (Action::ToggleHosts, Key::F3, ModifierType::empty()),
                (Action::About, Key::F1, ModifierType::empty()),
            ],
            ignore_function_keys: false,
        };
        assert_eq!(
            bindings.lookup(Key::F3, ModifierType::empty()),
            Some(Action::ToggleHosts)
        );
        assert_eq!(
            bindings.lookup(Key::F1, ModifierType::empty()),
            Some(Action::About)
        );
        // A function key alone does not answer to the same key with modifiers: programs use those.
        for mods in [
            ModifierType::CONTROL_MASK,
            ModifierType::SHIFT_MASK,
            ModifierType::ALT_MASK,
        ] {
            assert_eq!(bindings.lookup(Key::F3, mods), None);
            assert_eq!(bindings.lookup(Key::F1, mods), None);
        }
        assert!(
            is_function_key(Key::F2)
                && is_function_key(Key::KP_F1)
                && is_function_key(Key::KP_F4)
                && !is_function_key(Key::a)
                && !is_function_key(Key::Escape)
        );
    }

    #[test]
    fn ignore_function_keys_suppresses_f1_to_f12_only() {
        let ctrl_shift = ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK;
        let bindings = Bindings {
            entries: vec![
                (Action::QuickCommandsList, Key::F2, ModifierType::empty()),
                (Action::ToggleHosts, Key::F3, ModifierType::empty()),
                (Action::About, Key::F1, ModifierType::CONTROL_MASK),
                (Action::ToggleZoom, Key::z, ctrl_shift),
            ],
            ignore_function_keys: true,
        };
        assert_eq!(bindings.lookup(Key::F2, ModifierType::empty()), None);
        assert_eq!(bindings.lookup(Key::F3, ModifierType::empty()), None);
        assert_eq!(bindings.lookup(Key::KP_F1, ModifierType::empty()), None);
        assert_eq!(bindings.lookup(Key::F1, ModifierType::CONTROL_MASK), None);
        assert_eq!(
            bindings.lookup(Key::z, ctrl_shift),
            Some(Action::ToggleZoom)
        );
    }

    #[test]
    fn group_focus_and_zoom_shortcuts_exist() {
        for name in [
            "focus-group-up",
            "focus-group-down",
            "focus-group-left",
            "focus-group-right",
        ] {
            assert!(is_action_name(name), "missing action {name}");
            assert!(accelerators_of(&BTreeMap::new(), name, &[]).is_empty());
        }
        assert!(is_action_name("toggle-zoom"));
        assert_eq!(default_of(Action::ToggleZoom), "<Primary><Shift>z");
        assert!(is_action_name("next-split"));
        assert_eq!(default_of(Action::NextSplit), "<Primary>Tab");
        assert!(is_action_name("previous-split"));
        assert!(accelerators_of(&BTreeMap::new(), "previous-split", &[]).is_empty());
        assert!(is_action_name("next-session"));
        assert_eq!(default_of(Action::NextSession), "<Primary><Shift>Tab");
        assert!(is_action_name("previous-session"));
        assert!(accelerators_of(&BTreeMap::new(), "previous-session", &[]).is_empty());
    }

    #[test]
    fn iso_left_tab_normalizes_for_ctrl_shift_tab_and_leaves_shift_tab_free() {
        let ctrl_shift = ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK;
        let bindings = Bindings {
            entries: vec![
                (Action::NextSplit, Key::Tab, ModifierType::CONTROL_MASK),
                (Action::NextSession, Key::Tab, ctrl_shift),
            ],
            ignore_function_keys: false,
        };
        assert_eq!(
            bindings.lookup(Key::Tab, ModifierType::CONTROL_MASK),
            Some(Action::NextSplit)
        );
        assert_eq!(
            bindings.lookup(Key::ISO_Left_Tab, ctrl_shift),
            Some(Action::NextSession)
        );
        assert_eq!(
            bindings.lookup(Key::ISO_Left_Tab, ModifierType::CONTROL_MASK),
            Some(Action::NextSession)
        );
        assert_eq!(
            bindings.lookup(Key::ISO_Left_Tab, ModifierType::SHIFT_MASK),
            None
        );
    }

    #[test]
    #[ignore = "requires a GTK display; run on test VM"]
    fn gtk_fkeys_and_split_navigation_accelerators_parse_and_normalize() {
        gtk4::init().expect("GTK display");
        assert!(is_function_key_accelerator("F4"));
        assert!(is_function_key_accelerator("<Primary>F12"));
        assert!(is_function_key_accelerator("KP_F1"));
        assert!(!is_function_key_accelerator("<Primary>Tab"));

        let accel = accelerator_for(Key::ISO_Left_Tab, ModifierType::CONTROL_MASK);
        assert!(accel.contains("Shift"), "{accel}");
        assert!(accel.contains("Tab"), "{accel}");

        let defaults = Bindings::from_settings(&BTreeMap::new(), false);
        let ctrl_shift = ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK;
        assert_eq!(
            defaults.lookup(Key::Tab, ModifierType::CONTROL_MASK),
            Some(Action::NextSplit)
        );
        assert_eq!(
            defaults.lookup(Key::ISO_Left_Tab, ModifierType::CONTROL_MASK),
            Some(Action::NextSession)
        );
        assert_eq!(
            defaults.lookup(Key::z, ctrl_shift),
            Some(Action::ToggleZoom)
        );
        assert_eq!(defaults.lookup(Key::F1, ModifierType::empty()), None);

        let bypassed = Bindings::from_settings(&BTreeMap::new(), true);
        assert_eq!(bypassed.lookup(Key::F4, ModifierType::empty()), None);
        assert_eq!(
            bypassed.lookup(Key::z, ctrl_shift),
            Some(Action::ToggleZoom)
        );
    }

    #[test]
    #[ignore = "requires a GTK display for accelerator parsing; run under xvfb-run"]
    fn assistant_f4_default_yields_to_explicit_user_bindings() {
        gtk4::init().expect("GTK display");
        assert_eq!(default_of(Action::ToggleAiPanel), "F4");
        let defaults = Bindings::from_settings(&BTreeMap::new(), false);
        assert_eq!(
            defaults.lookup(Key::F4, ModifierType::empty()),
            Some(Action::ToggleAiPanel)
        );
        let overrides = BTreeMap::from([("about".into(), "F4".into())]);
        assert_eq!(
            Bindings::from_settings(&overrides, false).lookup(Key::F4, ModifierType::empty()),
            Some(Action::About)
        );
        let disabled = BTreeMap::from([("toggle-ai-panel".into(), String::new())]);
        assert_eq!(
            Bindings::from_settings(&disabled, false).lookup(Key::F4, ModifierType::empty()),
            None
        );
    }

    #[test]
    fn an_empty_value_turns_a_shortcut_off_and_another_replaces_it() {
        let mut overrides = BTreeMap::new();
        overrides.insert("toggle-hosts".to_string(), String::new());
        overrides.insert("about".to_string(), "<Primary>F1".to_string());
        assert!(accelerators_of(&overrides, "toggle-hosts", &[DEFAULT_TOGGLE_HOSTS]).is_empty());
        assert_eq!(
            accelerators_of(&overrides, "about", &["F1"]),
            ["<Primary>F1"]
        );
        assert_eq!(
            accelerators_of(&overrides, "find", &["<Primary>f"]),
            ["<Primary>f"]
        );
        assert_eq!(label_for(""), "Disabled");
    }

    #[test]
    fn the_quick_commands_bar_has_no_key_until_given_one() {
        let none = BTreeMap::new();
        assert!(accelerators_of(&none, "toggle-quick-bar", &[]).is_empty());
        assert!(is_action_name("toggle-quick-bar"));
    }

    #[test]
    fn f2_is_the_default_for_the_quick_commands_list() {
        assert_eq!(default_of(Action::QuickCommandsList), "F2");
        let bindings = Bindings {
            entries: vec![(Action::QuickCommandsList, Key::F2, ModifierType::empty())],
            ignore_function_keys: false,
        };
        assert_eq!(
            bindings.lookup(Key::F2, ModifierType::empty()),
            Some(Action::QuickCommandsList)
        );
        assert_eq!(bindings.lookup(Key::F2, ModifierType::CONTROL_MASK), None);
    }

    #[test]
    fn copy_and_paste_match_their_latin_keys() {
        let modifiers = ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK;
        let bindings = Bindings {
            entries: vec![
                (Action::Copy, Key::c, modifiers),
                (Action::Paste, Key::v, modifiers),
            ],
            ignore_function_keys: false,
        };

        assert_eq!(bindings.lookup(Key::c, modifiers), Some(Action::Copy));
        assert_eq!(bindings.lookup(Key::v, modifiers), Some(Action::Paste));
        assert_eq!(bindings.lookup(Key::x, modifiers), None);
    }

    #[test]
    fn letters_match_in_either_case() {
        let modifiers = ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK;
        let bindings = Bindings {
            entries: vec![(Action::Copy, Key::c, modifiers)],
            ignore_function_keys: false,
        };

        assert_eq!(bindings.lookup(Key::C, modifiers), Some(Action::Copy));
    }

    #[test]
    fn window_toggle_is_not_an_in_app_shortcut() {
        assert!(!is_action_name("toggle-window"));
        assert!(ACTIONS
            .iter()
            .all(|(_, _, _, defaults)| !defaults.contains(&"<Primary>grave")));
    }

    #[test]
    fn focus_shortcuts_exist_and_do_not_leak_across_modifiers() {
        let tab_actions = [
            (Action::FocusTab1, "focus-tab-1", "<Alt>1"),
            (Action::FocusTab2, "focus-tab-2", "<Alt>2"),
            (Action::FocusTab3, "focus-tab-3", "<Alt>3"),
            (Action::FocusTab4, "focus-tab-4", "<Alt>4"),
            (Action::FocusTab5, "focus-tab-5", "<Alt>5"),
            (Action::FocusTab6, "focus-tab-6", "<Alt>6"),
            (Action::FocusTab7, "focus-tab-7", "<Alt>7"),
            (Action::FocusTab8, "focus-tab-8", "<Alt>8"),
            (Action::FocusTab9, "focus-tab-9", "<Alt>9"),
        ];
        let session_actions = [
            (Action::FocusSession1, "focus-session-1", "<Primary><Alt>1"),
            (Action::FocusSession2, "focus-session-2", "<Primary><Alt>2"),
            (Action::FocusSession3, "focus-session-3", "<Primary><Alt>3"),
            (Action::FocusSession4, "focus-session-4", "<Primary><Alt>4"),
            (Action::FocusSession5, "focus-session-5", "<Primary><Alt>5"),
            (Action::FocusSession6, "focus-session-6", "<Primary><Alt>6"),
            (Action::FocusSession7, "focus-session-7", "<Primary><Alt>7"),
            (Action::FocusSession8, "focus-session-8", "<Primary><Alt>8"),
            (Action::FocusSession9, "focus-session-9", "<Primary><Alt>9"),
        ];
        let pane_actions = [
            (Action::FocusPaneUp, "focus-pane-up", "<Primary><Alt>Up"),
            (
                Action::FocusPaneDown,
                "focus-pane-down",
                "<Primary><Alt>Down",
            ),
            (
                Action::FocusPaneLeft,
                "focus-pane-left",
                "<Primary><Alt>Left",
            ),
            (
                Action::FocusPaneRight,
                "focus-pane-right",
                "<Primary><Alt>Right",
            ),
        ];

        for (action, name, expected_default) in tab_actions
            .into_iter()
            .chain(session_actions)
            .chain(pane_actions)
        {
            assert!(is_action_name(name), "missing action name {name}");
            assert_eq!(default_of(action), expected_default);
        }

        let ctrl_alt = ModifierType::CONTROL_MASK | ModifierType::ALT_MASK;
        let bindings = Bindings {
            entries: vec![
                (Action::FocusTab1, Key::_1, ModifierType::ALT_MASK),
                (Action::FocusSession1, Key::_1, ctrl_alt),
                (Action::FocusPaneUp, Key::Up, ctrl_alt),
                (Action::FindNext, Key::g, ModifierType::CONTROL_MASK),
                (Action::ZoomIn, Key::plus, ModifierType::CONTROL_MASK),
            ],
            ignore_function_keys: false,
        };

        assert_eq!(
            bindings.lookup(Key::_1, ModifierType::ALT_MASK),
            Some(Action::FocusTab1)
        );
        assert_eq!(
            bindings.lookup(Key::_1, ctrl_alt),
            Some(Action::FocusSession1)
        );
        // Ctrl+Shift+Alt+Up must not match <Primary><Alt>Up, and Ctrl+Shift+G must not match <Primary>g.
        assert_eq!(
            bindings.lookup(Key::Up, ctrl_alt | ModifierType::SHIFT_MASK),
            None
        );
        assert_eq!(
            bindings.lookup(
                Key::G,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK
            ),
            None
        );
        // Shifted punctuation fallback remains intact for <Primary>plus.
        assert_eq!(
            bindings.lookup(
                Key::plus,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK
            ),
            Some(Action::ZoomIn)
        );

        // Removing FocusSession1 must not cause Ctrl+Alt+1 or Super+Alt+1 to match FocusTab1.
        let without_session = Bindings {
            entries: vec![(Action::FocusTab1, Key::_1, ModifierType::ALT_MASK)],
            ignore_function_keys: false,
        };
        assert_eq!(without_session.lookup(Key::_1, ctrl_alt), None);
        assert_eq!(
            without_session.lookup(Key::_1, ModifierType::SUPER_MASK | ModifierType::ALT_MASK),
            None
        );
    }

    #[test]
    #[ignore = "requires a GTK display; run on test VM"]
    fn gtk_focus_shortcuts_parse_and_do_not_leak_disabled_session_to_tab() {
        gtk4::init().expect("GTK display");
        let defaults = Bindings::from_settings(&BTreeMap::new(), false);
        let digits = [
            Key::_1,
            Key::_2,
            Key::_3,
            Key::_4,
            Key::_5,
            Key::_6,
            Key::_7,
            Key::_8,
            Key::_9,
        ];
        let tab_actions = [
            Action::FocusTab1,
            Action::FocusTab2,
            Action::FocusTab3,
            Action::FocusTab4,
            Action::FocusTab5,
            Action::FocusTab6,
            Action::FocusTab7,
            Action::FocusTab8,
            Action::FocusTab9,
        ];
        let session_actions = [
            Action::FocusSession1,
            Action::FocusSession2,
            Action::FocusSession3,
            Action::FocusSession4,
            Action::FocusSession5,
            Action::FocusSession6,
            Action::FocusSession7,
            Action::FocusSession8,
            Action::FocusSession9,
        ];
        let ctrl_alt = ModifierType::CONTROL_MASK | ModifierType::ALT_MASK;
        for (idx, key) in digits.iter().enumerate() {
            assert_eq!(
                defaults.lookup(*key, ModifierType::ALT_MASK),
                Some(tab_actions[idx])
            );
            assert_eq!(defaults.lookup(*key, ctrl_alt), Some(session_actions[idx]));
        }
        assert_eq!(
            defaults.lookup(Key::Up, ctrl_alt),
            Some(Action::FocusPaneUp)
        );
        assert_eq!(
            defaults.lookup(Key::Down, ctrl_alt),
            Some(Action::FocusPaneDown)
        );
        assert_eq!(
            defaults.lookup(Key::Left, ctrl_alt),
            Some(Action::FocusPaneLeft)
        );
        assert_eq!(
            defaults.lookup(Key::Right, ctrl_alt),
            Some(Action::FocusPaneRight)
        );

        let disabled_session = BTreeMap::from([("focus-session-1".into(), String::new())]);
        let bindings = Bindings::from_settings(&disabled_session, false);
        assert_eq!(
            bindings.lookup(Key::_1, ModifierType::ALT_MASK),
            Some(Action::FocusTab1)
        );
        assert_eq!(bindings.lookup(Key::_1, ctrl_alt), None);
    }

    #[test]
    fn clear_scrollback_shortcut_defaults_to_ctrl_shift_k() {
        assert!(is_action_name("clear-scrollback"));
        assert_eq!(default_of(Action::ClearScrollback), "<Primary><Shift>k");
        let ctrl_shift = ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK;
        let bindings = Bindings {
            entries: vec![(Action::ClearScrollback, Key::k, ctrl_shift)],
            ignore_function_keys: false,
        };
        assert_eq!(
            bindings.lookup(Key::k, ctrl_shift),
            Some(Action::ClearScrollback)
        );
        assert_eq!(
            bindings.lookup(Key::K, ctrl_shift),
            Some(Action::ClearScrollback)
        );
        assert_eq!(bindings.lookup(Key::k, ModifierType::CONTROL_MASK), None);
    }
}
