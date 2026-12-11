//! Advanced Paste: a multi-line paste is shown, and can be edited, before it reaches the terminal.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};

use crate::paste::{self, Indent, Options};
use crate::settings::Settings;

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
    let window = gtk4::Window::builder()
        .title(crate::i18n::text("Advanced Paste", "Расширенная вставка"))
        .transient_for(parent)
        .modal(true)
        .default_width(560)
        .default_height(440)
        .build();
    crate::modal::style_window(&window, true);

    let view = gtk4::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk4::WrapMode::None)
        .left_margin(8)
        .right_margin(8)
        .top_margin(6)
        .bottom_margin(6)
        .build();
    apply_font(&view, family, points);
    let buffer = view.buffer();
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&view)
        .hexpand(true)
        .vexpand(true)
        .min_content_height(200)
        .build();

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
        Rc::new(move || {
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
    content.append(&scroll);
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
    let family = family.replace('\\', "\\\\").replace('"', "\\\"");
    let provider = gtk4::CssProvider::new();
    provider.load_from_data(&format!(
        "textview.{CLASS} {{ font-family: \"{family}\", monospace; font-size: {points}pt; }}"
    ));
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    view.add_css_class(CLASS);
}
