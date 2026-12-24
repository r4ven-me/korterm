//! Find in the scrollback: the search bar above the panes and the state behind it.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use korterm_core::{Match, Pattern, SearchOptions, Session};

const STYLE: &str = r#"
.find-bar {
    background-color: #3b4252;
    border: 1px solid #4c566a;
    border-radius: 10px;
}
.find-bar entry,
.find-bar button {
    border-radius: 8px;
}
/* In the built-in look the find bar must not take the light controls of the GTK theme (Mint-Y
   paints entries white). */
window.korterm-own-colors .find-bar entry {
    background-image: none;
    background-color: #2e3440;
    color: #fbfdf5;
    caret-color: #fbfdf5;
    border: 1px solid #4c566a;
    box-shadow: none;
}
window.korterm-own-colors .find-bar entry > text {
    background: transparent;
    color: inherit;
    caret-color: inherit;
    border: none;
    box-shadow: none;
}
window.korterm-own-colors .find-bar entry.find-error { color: #fbfdf0; }
window.korterm-own-colors .find-bar entry:focus-within {
    border-color: #88c0d0;
}
window.korterm-own-colors .find-bar button {
    background-image: none;
    background-color: transparent;
    color: #fbfdf5;
    border: 1px solid transparent;
    box-shadow: none;
}
window.korterm-own-colors .find-bar button:hover {
    background-color: #434c5e;
    color: #fdfdfd;
}
window.korterm-own-colors .find-bar button:checked {
    background-color: #4c566a;
    color: #fdfdfd;
}
window.korterm-own-colors .find-bar label {
    color: #fbfdf3;
}
entry.find-error {
    color: #ff7b72;
}
.find-status {
    font-size: 0.9em;
}
"#;

/// Identifies the pane a search belongs to: the active tab and its active pane.
pub type Owner = (usize, usize);

/// What the bar reports after a query or a step.
pub enum Outcome {
    Empty,
    Invalid(String),
    Found,
    NotFound,
}

/// Matches to highlight in the visible rows, and the one the search is on.
pub struct Marks {
    pub matches: Vec<Match>,
    pub current: Option<Match>,
}

/// The pattern and the current match of the search running in one pane.
#[derive(Default)]
pub struct Search {
    pattern: Option<Pattern>,
    current: Option<Match>,
    owner: Option<Owner>,
}

impl Search {
    /// Compiles a new query and jumps to the first match below the top of the view.
    pub fn query(
        &mut self,
        session: &Session,
        owner: Owner,
        text: &str,
        options: SearchOptions,
    ) -> Outcome {
        self.owner = Some(owner);
        self.current = None;
        if text.is_empty() {
            self.pattern = None;
            return Outcome::Empty;
        }
        let mut pattern = match Pattern::new(text, options) {
            Ok(pattern) => pattern,
            Err(err) => {
                self.pattern = None;
                return Outcome::Invalid(err);
            }
        };
        let found = session.find(&mut pattern, None, true);
        self.pattern = Some(pattern);
        self.jump(session, found)
    }

    /// Moves to the next or previous match, wrapping around the scrollback.
    pub fn step(&mut self, session: &Session, owner: Owner, forward: bool) -> Outcome {
        let Some(pattern) = self.pattern.as_mut() else {
            return Outcome::Empty;
        };
        // A match found in another pane says nothing about this one.
        let current = if self.owner == Some(owner) {
            self.current.clone()
        } else {
            None
        };
        self.owner = Some(owner);
        let found = session.find(pattern, current.as_ref(), forward);
        self.jump(session, found)
    }

    /// Matches to paint for the pane `owner`, or `None` when no search runs.
    pub fn marks(&mut self, session: &Session, owner: Owner) -> Option<Marks> {
        let pattern = self.pattern.as_mut()?;
        let current = if self.owner == Some(owner) {
            self.current.clone()
        } else {
            None
        };
        Some(Marks {
            matches: session.visible_matches(pattern),
            current,
        })
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn current_line(&self, owner: Owner) -> Option<i32> {
        (self.owner == Some(owner))
            .then_some(self.current.as_ref())
            .flatten()
            .map(|found| found.start().line.0)
    }

    fn jump(&mut self, session: &Session, found: Option<Match>) -> Outcome {
        let outcome = match &found {
            Some(found) => {
                session.reveal(found.start().line.0);
                Outcome::Found
            }
            None => Outcome::NotFound,
        };
        self.current = found;
        outcome
    }
}

/// The search bar: a text field, case and regex switches, previous and next buttons, a status
/// label and a close button.
#[derive(Clone)]
pub struct Bar {
    pub widget: gtk4::Box,
    entry: gtk4::Entry,
    case: gtk4::ToggleButton,
    regex: gtk4::ToggleButton,
    previous: gtk4::Button,
    next: gtk4::Button,
    close: gtk4::Button,
    status: gtk4::Label,
}

impl Bar {
    pub fn new() -> Self {
        install_css();

        let entry = gtk4::Entry::new();
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some(crate::i18n::text(
            "Find in terminal",
            "Поиск в терминале",
        )));
        let case = gtk4::ToggleButton::with_label("Aa");
        crate::chrome::set_tooltip(&case, crate::i18n::text("Match case", "Учитывать регистр"));
        let regex = gtk4::ToggleButton::with_label(".*");
        crate::chrome::set_tooltip(
            &regex,
            crate::i18n::text("Regular expression", "Регулярное выражение"),
        );
        let previous = flat_button(
            "korterm-tabler-arrow-up-symbolic",
            crate::i18n::text(
                "Previous match (Shift+Enter)",
                "Предыдущее совпадение (Shift+Enter)",
            ),
        );
        let next = flat_button(
            "korterm-tabler-arrow-down-symbolic",
            crate::i18n::text("Next match (Enter)", "Следующее совпадение (Enter)"),
        );
        let status = gtk4::Label::new(None);
        status.add_css_class("find-status");
        status.set_width_chars(16);
        status.set_xalign(0.0);
        let close = flat_button(
            "korterm-tabler-x-symbolic",
            crate::i18n::text("Close (Escape)", "Закрыть (Escape)"),
        );
        close.add_css_class("close-action");

        let widget = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        widget.set_margin_top(4);
        widget.set_margin_bottom(4);
        widget.set_margin_start(8);
        widget.set_margin_end(8);
        for child in [
            entry.upcast_ref::<gtk4::Widget>(),
            case.upcast_ref(),
            regex.upcast_ref(),
            previous.upcast_ref(),
            next.upcast_ref(),
            status.upcast_ref(),
            close.upcast_ref(),
        ] {
            widget.append(child);
        }
        widget.add_css_class("find-bar");
        widget.set_visible(false);

        Self {
            widget,
            entry,
            case,
            regex,
            previous,
            next,
            close,
            status,
        }
    }

    /// Wires the bar to the window. `on_query` runs when the text or a switch changes,
    /// `on_step` with `true` for next and `false` for previous, `on_close` on Escape.
    pub fn connect(
        &self,
        on_query: impl Fn() + 'static,
        on_step: impl Fn(bool) + 'static,
        on_close: impl Fn() + 'static,
    ) {
        let on_query: Rc<dyn Fn()> = Rc::new(on_query);
        let on_step: Rc<dyn Fn(bool)> = Rc::new(on_step);
        let on_close: Rc<dyn Fn()> = Rc::new(on_close);

        {
            let on_query = Rc::clone(&on_query);
            self.entry.connect_changed(move |_| on_query());
        }
        for switch in [&self.case, &self.regex] {
            let on_query = Rc::clone(&on_query);
            switch.connect_toggled(move |_| on_query());
        }
        {
            let on_step = Rc::clone(&on_step);
            self.entry.connect_activate(move |_| on_step(true));
        }
        // Shift+Enter and Escape are taken before the entry sees them.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        {
            let on_step = Rc::clone(&on_step);
            let on_close = Rc::clone(&on_close);
            keys.connect_key_pressed(move |_, key, _, state| {
                let enter = key == gdk::Key::Return || key == gdk::Key::KP_Enter;
                if key == gdk::Key::Escape {
                    on_close();
                    return glib::Propagation::Stop;
                }
                if enter && state.contains(gdk::ModifierType::SHIFT_MASK) {
                    on_step(false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        self.entry.add_controller(keys);

        {
            let on_step = Rc::clone(&on_step);
            self.previous.connect_clicked(move |_| on_step(false));
        }
        {
            let on_step = Rc::clone(&on_step);
            self.next.connect_clicked(move |_| on_step(true));
        }
        self.close.connect_clicked(move |_| on_close());
    }

    pub fn text(&self) -> String {
        self.entry.text().to_string()
    }

    pub fn options(&self) -> SearchOptions {
        SearchOptions {
            regex: self.regex.is_active(),
            case_sensitive: self.case.is_active(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.widget.is_visible()
    }

    /// Shows the bar and puts the cursor in the text field, with the old text selected.
    pub fn open(&self) {
        self.widget.set_visible(true);
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
        let entry = self.entry.clone();
        glib::idle_add_local_once(move || {
            if entry.is_mapped() {
                entry.grab_focus();
                entry.select_region(0, -1);
            }
        });
    }

    pub fn close(&self) {
        self.widget.set_visible(false);
        self.status.set_label("");
        self.entry.remove_css_class("find-error");
    }

    pub fn show(&self, outcome: &Outcome) {
        let (text, invalid) = match outcome {
            Outcome::Empty | Outcome::Found => (String::new(), false),
            Outcome::NotFound => (
                crate::i18n::text("No matches", "Совпадений нет").to_string(),
                false,
            ),
            Outcome::Invalid(err) => (
                format!(
                    "{}: {err}",
                    crate::i18n::text("Invalid pattern", "Некорректный шаблон")
                ),
                true,
            ),
        };
        self.status.set_label(&text);
        if invalid {
            self.entry.add_css_class("find-error");
        } else {
            self.entry.remove_css_class("find-error");
        }
    }
}

fn flat_button(icon: &str, tooltip: &str) -> gtk4::Button {
    let button = crate::tabler_icons::named_button(icon);
    button.add_css_class("flat");
    crate::chrome::set_tooltip(&button, tooltip);
    button
}

fn install_css() {
    crate::chrome_theme::register(STYLE);
}
