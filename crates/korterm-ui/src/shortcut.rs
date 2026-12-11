//! Keyboard shortcuts: the actions the terminal performs, their default keys, and the
//! lookup from a key press to an action. The keys come from the config's `shortcuts:`
//! section, which overrides the defaults action by action.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use gtk4::gdk::{Key, ModifierType};

/// Something a shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    SplitSide,
    SplitStack,
    ClosePane,
    Copy,
    Paste,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ScrollPageUp,
    ScrollPageDown,
    NewWindow,
    Find,
    FindNext,
    FindPrevious,
    ToggleWindow,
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
            Action::ToggleWindow,
            "toggle-window",
            crate::i18n::text("Show or hide KorTerm", "Показать или скрыть KorTerm"),
            &["<Primary>grave"],
        ),
        (
            Action::ToggleHosts,
            "toggle-hosts",
            crate::i18n::text("Show or hide the SSH hosts", "Показать или скрыть SSH-узлы"),
            &["F2"],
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
            &["F3"],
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
            &["F1"],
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

/// Whether `key` is F1 to F12: a key that may be a shortcut by itself.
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
    )
}

/// Whether `name` is the config name of an action.
pub fn is_action_name(name: &str) -> bool {
    ACTIONS.iter().any(|(_, action, _, _)| *action == name)
}

/// The key bindings in effect: every accelerator resolved to a key and modifiers.
pub struct Bindings {
    entries: Vec<(Action, Key, ModifierType)>,
}

impl Bindings {
    /// Builds the bindings from the defaults and the user's overrides. An accelerator GTK
    /// does not understand is reported and skipped.
    pub fn from_settings(overrides: &BTreeMap<String, String>) -> Self {
        let mut entries = Vec::new();
        // Explicit bindings must win over newly introduced defaults, including F4.
        let mut actions: Vec<_> = ACTIONS.iter().collect();
        actions.sort_by_key(|(_, name, _, _)| !overrides.contains_key(*name));
        for (action, name, _, defaults) in actions {
            for accelerator in accelerators_of(overrides, name, defaults) {
                match gtk4::accelerator_parse(accelerator) {
                    Some((key, mods)) => entries.push((*action, key.to_lower(), mods)),
                    None => eprintln!(
                        "korterm: {} {accelerator:?} {} {name}",
                        crate::i18n::text("unknown shortcut", "неизвестное сочетание клавиш"),
                        crate::i18n::text("for", "для")
                    ),
                }
            }
        }
        Self { entries }
    }

    /// The action bound to a key press, if any. `key` is the Latin key of the press (see
    /// `input::latin_keyval`). Lock keys and other non-modifier bits are ignored, and letters
    /// match in either case.
    pub fn lookup(&self, key: Key, state: ModifierType) -> Option<Action> {
        let mods = shortcut_modifiers(state);
        let key = key.to_lower();
        // An exact match wins. Otherwise a binding matches when its modifiers are all held:
        // Ctrl+Shift+= produces '+' with Shift set, and "<Primary>plus" still means it.
        let exact = self
            .entries
            .iter()
            .find(|(_, bound, bound_mods)| *bound == key && *bound_mods == mods);
        let found = exact.or_else(|| {
            self.entries
                .iter()
                // Not for a binding without modifiers: F2 alone must not answer to Ctrl+F2.
                .find(|(_, bound, bound_mods)| {
                    *bound == key && !bound_mods.is_empty() && mods.contains(*bound_mods)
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
    gtk4::accelerator_name(key, shortcut_modifiers(state)).to_string()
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
    fn f1_and_f2_are_the_defaults_for_about_and_the_host_list() {
        assert_eq!(default_of(Action::ToggleHosts), "F2");
        assert_eq!(default_of(Action::About), "F1");
        let bindings = Bindings {
            entries: vec![
                (Action::ToggleHosts, Key::F2, ModifierType::empty()),
                (Action::About, Key::F1, ModifierType::empty()),
            ],
        };
        assert_eq!(
            bindings.lookup(Key::F2, ModifierType::empty()),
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
            assert_eq!(bindings.lookup(Key::F2, mods), None);
            assert_eq!(bindings.lookup(Key::F1, mods), None);
        }
        assert!(
            is_function_key(Key::F2) && !is_function_key(Key::a) && !is_function_key(Key::Escape)
        );
    }

    #[test]
    #[ignore = "requires a GTK display for accelerator parsing; run under xvfb-run"]
    fn assistant_f4_default_yields_to_explicit_user_bindings() {
        gtk4::init().expect("GTK display");
        assert_eq!(default_of(Action::ToggleAiPanel), "F4");
        let defaults = Bindings::from_settings(&BTreeMap::new());
        assert_eq!(
            defaults.lookup(Key::F4, ModifierType::empty()),
            Some(Action::ToggleAiPanel)
        );
        let overrides = BTreeMap::from([("about".into(), "F4".into())]);
        assert_eq!(
            Bindings::from_settings(&overrides).lookup(Key::F4, ModifierType::empty()),
            Some(Action::About)
        );
        let disabled = BTreeMap::from([("toggle-ai-panel".into(), String::new())]);
        assert_eq!(
            Bindings::from_settings(&disabled).lookup(Key::F4, ModifierType::empty()),
            None
        );
    }

    #[test]
    fn an_empty_value_turns_a_shortcut_off_and_another_replaces_it() {
        let mut overrides = BTreeMap::new();
        overrides.insert("toggle-hosts".to_string(), String::new());
        overrides.insert("about".to_string(), "<Primary>F1".to_string());
        assert!(accelerators_of(&overrides, "toggle-hosts", &["F2"]).is_empty());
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
    fn f3_is_the_default_for_the_quick_commands_list() {
        assert_eq!(default_of(Action::QuickCommandsList), "F3");
        let bindings = Bindings {
            entries: vec![(Action::QuickCommandsList, Key::F3, ModifierType::empty())],
        };
        assert_eq!(
            bindings.lookup(Key::F3, ModifierType::empty()),
            Some(Action::QuickCommandsList)
        );
        assert_eq!(bindings.lookup(Key::F3, ModifierType::CONTROL_MASK), None);
    }

    #[test]
    fn copy_and_paste_match_their_latin_keys() {
        let modifiers = ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK;
        let bindings = Bindings {
            entries: vec![
                (Action::Copy, Key::c, modifiers),
                (Action::Paste, Key::v, modifiers),
            ],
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
        };

        assert_eq!(bindings.lookup(Key::C, modifiers), Some(Action::Copy));
    }

    #[test]
    fn toggle_is_bound_to_grave() {
        let modifiers = ModifierType::CONTROL_MASK;
        let bindings = Bindings {
            entries: vec![(Action::ToggleWindow, Key::grave, modifiers)],
        };

        assert_eq!(
            bindings.lookup(Key::grave, modifiers),
            Some(Action::ToggleWindow)
        );
    }
}
