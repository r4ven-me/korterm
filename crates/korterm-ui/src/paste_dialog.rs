//! Advanced Paste: a multi-line paste is shown, and can be edited, before it reaches the terminal.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};

use crate::paste::{self, Indent, Options};
use crate::settings::Settings;

type DialogEntry = (glib::WeakRef<gtk4::Window>, glib::WeakRef<gtk4::Window>);

thread_local! {
    static OPEN_DIALOGS: RefCell<Vec<DialogEntry>> = const { RefCell::new(Vec::new()) };
    static FONT_PROVIDER: RefCell<Option<(gdk::Display, gtk4::CssProvider)>> = const { RefCell::new(None) };
}

/// The option controls of the dialog.
#[derive(Clone)]
struct Controls {
    tabs: gtk4::CheckButton,
    spaces: gtk4::CheckButton,
    width: gtk4::SpinButton,
    crlf: gtk4::CheckButton,
}

impl Controls {
    fn options(&self) -> Options {
        let indent = if self.tabs.is_active() {
            Indent::TabsToSpaces
        } else if self.spaces.is_active() {
            Indent::SpacesToTabs
        } else {
            Indent::Keep
        };
        Options {
            indent,
            width: self.width.value_as_int().clamp(1, 16) as usize,
            crlf_to_lf: self.crlf.is_active(),
        }
    }
}

fn remove_dialog(win: &gtk4::Window) {
    OPEN_DIALOGS.with_borrow_mut(|dialogs| {
        dialogs.retain(|(_, d)| d.upgrade().is_some_and(|w| w != *win));
    });
}

/// Returns `true` when `parent` currently has an open Advanced Paste dialog.
pub(crate) fn is_active(parent: &gtk4::Window) -> bool {
    OPEN_DIALOGS.with_borrow_mut(|dialogs| {
        dialogs.retain(|(p, d)| p.upgrade().is_some() && d.upgrade().is_some());
        dialogs
            .iter()
            .any(|(p, _)| p.upgrade().as_ref() == Some(parent))
    })
}

/// Opens the dialog for `text`. `on_paste` receives the text as it stands in the dialog when
/// Paste is pressed. Changing an option rebuilds the text from the original, so edits made
/// before that are replaced; the option labels say so.
///
/// The text is shown in the terminal's font: `family` at `points`.
pub fn open(
    parent: &gtk4::Window,
    text: &str,
    settings: &Settings,
    family: &str,
    points: f32,
    on_paste: Rc<dyn Fn(String)>,
) {
    if crate::confirm_overlay::is_active(parent) {
        return;
    }
    let existing = OPEN_DIALOGS.with_borrow_mut(|dialogs| {
        dialogs.retain(|(p, d)| p.upgrade().is_some() && d.upgrade().is_some());
        dialogs
            .iter()
            .find(|(p, _)| p.upgrade().as_ref() == Some(parent))
            .and_then(|(_, d)| d.upgrade())
    });
    if let Some(dialog) = existing {
        dialog.present();
        return;
    }

    let window = gtk4::Window::builder()
        .title(crate::i18n::text("Advanced Paste", "Расширенная вставка"))
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .default_width(560)
        .default_height(440)
        .build();
    crate::modal::style_window(&window, true);
    OPEN_DIALOGS.with_borrow_mut(|dialogs| {
        dialogs.push((parent.downgrade(), window.downgrade()));
    });
    type PendingPaste = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;
    let pending_paste: PendingPaste = Rc::new(RefCell::new(Some(on_paste)));
    {
        let pending_paste = Rc::clone(&pending_paste);
        window.connect_close_request(move |win| {
            pending_paste.borrow_mut().take();
            remove_dialog(win);
            glib::Propagation::Proceed
        });
    }
    {
        let pending_paste = Rc::clone(&pending_paste);
        window.connect_destroy(move |win| {
            pending_paste.borrow_mut().take();
            remove_dialog(win);
        });
    }

    let view = gtk4::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk4::WrapMode::None)
        .left_margin(8)
        .right_margin(8)
        .top_margin(6)
        .bottom_margin(6)
        .build();
    view.add_css_class("korterm-code-text");
    view.update_property(&[gtk4::accessible::Property::Label(crate::i18n::text(
        "Text to paste",
        "Текст для вставки",
    ))]);
    apply_font(&view, family, points);
    let buffer = view.buffer();
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&view)
        .hexpand(true)
        .vexpand(true)
        .min_content_height(200)
        .build();
    scroll.add_css_class("korterm-code-scroll");
    let code_frame = gtk4::Frame::new(None);
    code_frame.add_css_class("korterm-code-frame");
    code_frame.set_hexpand(true);
    code_frame.set_vexpand(true);
    code_frame.set_child(Some(&scroll));

    let keep = gtk4::CheckButton::builder()
        .label(crate::i18n::text("Keep indentation", "Сохранить отступы"))
        .build();
    crate::chrome::set_tooltip(
        &keep,
        crate::i18n::text(
            "Lines keep their leading tabs and spaces",
            "Сохранить начальные табуляции и пробелы в строках",
        ),
    );
    let tabs = gtk4::CheckButton::builder()
        .label(crate::i18n::text("Tabs to spaces", "Табуляции в пробелы"))
        .group(&keep)
        .build();
    crate::chrome::set_tooltip(
        &tabs,
        crate::i18n::text(
            "Each tab becomes the spaces up to the next tab stop",
            "Заменять каждую табуляцию пробелами до следующей позиции табуляции",
        ),
    );
    let spaces = gtk4::CheckButton::builder()
        .label(crate::i18n::text("Spaces to tabs", "Пробелы в табуляции"))
        .group(&keep)
        .build();
    crate::chrome::set_tooltip(
        &spaces,
        crate::i18n::text(
            "Each group of tab-width leading spaces becomes one tab",
            "Заменять каждую группу начальных пробелов ширины табуляции одной табуляцией",
        ),
    );
    match settings.paste_indent {
        Indent::Keep => keep.set_active(true),
        Indent::TabsToSpaces => tabs.set_active(true),
        Indent::SpacesToTabs => spaces.set_active(true),
    }
    let width = gtk4::SpinButton::with_range(1.0, 16.0, 1.0);
    width.set_value(f64::from(settings.paste_tab_width));
    let width_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    width_row.append(&gtk4::Label::new(Some(crate::i18n::text(
        "Tab width",
        "Ширина табуляции",
    ))));
    width_row.append(&width);
    let crlf = gtk4::CheckButton::with_label(crate::i18n::text(
        "Convert CRLF and CR to LF",
        "Преобразовать CRLF и CR в LF",
    ));
    crlf.set_active(settings.paste_crlf_to_lf);

    let controls = Controls {
        tabs: tabs.clone(),
        spaces: spaces.clone(),
        width: width.clone(),
        crlf: crlf.clone(),
    };
    let original = text.to_string();
    let show = {
        let buffer = buffer.clone();
        let controls = controls.clone();
        Rc::new(move || {
            buffer.set_text(&paste::prepare(&original, controls.options()));
        })
    };
    show();
    for button in [&keep, &tabs, &spaces] {
        let show = Rc::clone(&show);
        button.connect_toggled(move |_| show());
    }
    {
        let show = Rc::clone(&show);
        width.connect_value_changed(move |_| show());
    }
    {
        let show = Rc::clone(&show);
        crlf.connect_toggled(move |_| show());
    }

    let cancel = gtk4::Button::with_label(crate::i18n::text("Cancel", "Отмена"));
    cancel.add_css_class("korterm-modal-cancel");
    let paste_button = gtk4::Button::with_label(crate::i18n::text("Paste", "Вставить"));
    paste_button.add_css_class("suggested-action");
    {
        let window = window.clone();
        cancel.connect_clicked(move |_| window.close());
    }
    // Shared by the Paste button and Ctrl+Enter.
    let commit = {
        let window = window.clone();
        let pending_paste = Rc::clone(&pending_paste);
        Rc::new(move || {
            let Some(on_paste) = pending_paste.borrow_mut().take() else {
                return;
            };
            let (start, end) = buffer.bounds();
            let text = buffer.text(&start, &end, false);
            window.close();
            on_paste(text.to_string());
        })
    };
    paste_button.connect_clicked({
        let commit = Rc::clone(&commit);
        move |_| commit()
    });
    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.add_css_class("korterm-modal-actions");
    buttons.set_halign(gtk4::Align::End);
    buttons.append(&cancel);
    buttons.append(&paste_button);

    let options = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    options.append(
        &gtk4::Label::builder()
            .label(crate::i18n::text("Transform", "Преобразование"))
            .xalign(0.0)
            .build(),
    );
    options.append(&keep);
    options.append(&tabs);
    options.append(&spaces);
    options.append(&width_row);
    options.append(&crlf);

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_hexpand(true);
    content.set_vexpand(true);
    content.append(&code_frame);
    content.append(&options);
    content.append(&buttons);
    window.set_child(Some(&crate::modal::wrap_body(&content)));

    // Capture phase, so Ctrl+Enter pastes before the text view takes Enter as a new line.
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let weak = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            if key == gdk::Key::Escape {
                if let Some(window) = weak.upgrade() {
                    window.close();
                }
                return glib::Propagation::Stop;
            }
            let enter = key == gdk::Key::Return || key == gdk::Key::KP_Enter;
            if enter && state.contains(gdk::ModifierType::CONTROL_MASK) {
                commit();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);
    window.present();
    view.grab_focus();
}

/// Gives `view` the terminal's font. A display-wide provider keyed on a CSS class is used because
/// GTK resets a font set on the widget's Pango context whenever its style changes.
pub(crate) fn apply_font(view: &gtk4::TextView, family: &str, points: f32) {
    const CLASS: &str = "korterm-paste-text";
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let clean: String = family.trim().chars().filter(|c| !c.is_control()).collect();
    let size = if points.is_finite() && points > 0.0 {
        points
    } else {
        12.0
    };
    let rule = if clean.is_empty() {
        format!(
            "textview.{CLASS}, textview.{CLASS} text {{ font-family: monospace; font-size: {size}pt; }}"
        )
    } else {
        let escaped = clean.replace('\\', "\\\\").replace('"', "\\\"");
        format!(
            "textview.{CLASS}, textview.{CLASS} text {{ font-family: \"{escaped}\", monospace; font-size: {size}pt; }}"
        )
    };
    let provider = gtk4::CssProvider::new();
    provider.load_from_data(&rule);
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    // Install the new provider before removing the old one to avoid GTK 4.24 style snapshot crashes.
    let previous = FONT_PROVIDER.with_borrow_mut(|slot| slot.replace((display, provider)));
    if let Some((old_display, old_provider)) = previous {
        gtk4::style_context_remove_provider_for_display(&old_display, &old_provider);
    }
    view.add_css_class(CLASS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a GTK display; run on test VM"]
    fn gtk_advanced_paste_normalizes_crlf_and_avoids_stacking() {
        gtk4::init().unwrap();
        crate::tabler_icons::init();
        crate::chrome_theme::set_theme(
            &korterm_render::Theme::kornord_dark(),
            crate::settings::InterfaceColors::Terminal,
        );
        let parent = gtk4::Window::new();
        parent.present();
        let pasted: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let settings = Settings::default();

        open(&parent, "a\r\nb\r\n", &settings, "Monospace\n", 12.0, {
            let pasted = Rc::clone(&pasted);
            Rc::new(move |text| *pasted.borrow_mut() = Some(text))
        });
        open(
            &parent,
            "second\r\ntext\r\n",
            &settings,
            "Monospace",
            12.0,
            Rc::new(|_| {}),
        );

        let dialogs: Vec<gtk4::Window> = gtk4::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Window>().ok())
            .filter(|w| w.transient_for().as_ref() == Some(&parent))
            .collect();
        assert_eq!(
            dialogs.len(),
            1,
            "opening Advanced Paste twice for the same parent must not stack dialogs"
        );
        let dialog = &dialogs[0];

        fn walk(widget: &gtk4::Widget, f: &mut impl FnMut(&gtk4::Widget)) {
            f(widget);
            let mut child = widget.first_child();
            while let Some(current) = child {
                walk(&current, f);
                child = current.next_sibling();
            }
        }
        let mut has_frame = false;
        let mut text_view: Option<gtk4::TextView> = None;
        let mut paste_btn: Option<gtk4::Button> = None;
        walk(dialog.upcast_ref(), &mut |w| {
            if w.has_css_class("korterm-code-frame") {
                has_frame = true;
            }
            if w.has_css_class("korterm-code-text") {
                text_view = w.clone().downcast::<gtk4::TextView>().ok();
            }
            if w.has_css_class("suggested-action") {
                paste_btn = w.clone().downcast::<gtk4::Button>().ok();
            }
        });
        assert!(has_frame);
        let view = text_view.expect("TextView");
        let buf = view.buffer();
        let (start, end) = buf.bounds();
        assert_eq!(buf.text(&start, &end, false), "a\nb\n");
        assert!(is_active(&parent));

        paste_btn.expect("Paste button").emit_clicked();
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(*pasted.borrow(), Some("a\nb\n".to_string()));
        assert!(!is_active(&parent));
        parent.close();
    }
}
