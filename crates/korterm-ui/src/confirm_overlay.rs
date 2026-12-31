//! In-window command confirmation overlay with live background blur and entrance animation.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use kor_ui::confirm_overlay::{
    clamp_card_bounds, measure_text_width, preferred_card_width, CustomOverlayCard,
};

use crate::i18n::text;

type ConfirmDone = Rc<RefCell<Option<Box<dyn FnOnce(Option<String>)>>>>;

const STYLE: &str = r#"
.confirm-backdrop {
    background-color: alpha(#2e3440, 0.56);
}
.confirm-card {
    background-color: #343b49;
    color: #fbfdf2;
    border: 1px solid #5e81ac;
    border-radius: 14px;
    box-shadow: 0 18px 48px rgba(0, 0, 0, 0.55), 0 0 0 1px alpha(#88c0d0, 0.18), inset 0 1px 0 alpha(#eceff4, 0.08);
    padding: 0;
}
.confirm-card-inner {
    padding: 18px 20px;
}
.confirm-resize-grip {
    opacity: 0.72;
}
.confirm-resize-grip:hover {
    opacity: 1.0;
}
.confirm-accent-bar {
    min-height: 3px;
    border-radius: 2px;
    background-image: linear-gradient(to right, #88c0d0, #81a1c1);
    margin-bottom: 4px;
}
.confirm-icon-badge {
    min-width: 34px;
    min-height: 34px;
    border-radius: 10px;
    background-color: alpha(#88c0d0, 0.16);
    border: 1px solid alpha(#88c0d0, 0.35);
    color: #fbfdf6;
}
.confirm-title {
    font-weight: 700;
    font-size: 1.08em;
    color: #fbfdf2;
}
.confirm-subtitle {
    font-size: 0.88em;
    color: #fbfdf3;
}
.confirm-target-pill {
    background-color: #2e3440;
    color: #fbfdf2;
    border: 1px solid #4c566a;
    border-radius: 999px;
    padding: 3px 10px;
    font-size: 0.85em;
    font-weight: 600;
}
.confirm-target-pill image {
    color: #fbfdf6;
}
.confirm-code-frame {
    background-color: #2e3440;
    color: #fbfdf5;
    border: 1px solid #4c566a;
    border-radius: 8px;
}
.confirm-code-header {
    background-color: alpha(#3b4252, 0.65);
    border-bottom: 1px solid #4c566a;
    border-radius: 7px 7px 0 0;
    padding: 4px 6px 4px 10px;
}
.confirm-code-lang {
    font-size: 0.85em;
    font-weight: 600;
    color: #fbfdf3;
}
.confirm-copy-button {
    min-height: 28px;
    min-width: 28px;
    padding: 2px 8px;
    border-radius: 6px;
    background-image: none;
    background-color: transparent;
    color: #fbfdf5;
    border: 1px solid transparent;
    box-shadow: none;
}
.confirm-copy-button:hover {
    background-color: #434c5e;
    color: #fdfdfd;
}
.confirm-copy-button:focus-visible {
    outline: 2px solid #88c0d0;
    outline-offset: -2px;
}
.confirm-code-text {
    background: transparent;
    color: #fbfdf5;
    padding: 10px 12px 14px 12px;
}
.confirm-code-text text {
    background: transparent;
    color: inherit;
}
label.confirm-edit-error {
    color: #fbfdf0;
    font-size: 0.9em;
}
.confirm-code-text selection {
    background-color: #434c5e;
    color: #fdfdfd;
}
.confirm-code-scroll scrollbar {
    background: transparent;
    border: none;
}
.confirm-code-scroll scrollbar.vertical { min-width: 10px; }
.confirm-code-scroll scrollbar.horizontal { min-height: 10px; }
.confirm-code-scroll scrollbar trough {
    background: transparent;
    border: none;
}
.confirm-code-scroll scrollbar.vertical slider {
    min-width: 4px;
    min-height: 24px;
    margin: 3px;
    border-radius: 4px;
    background-color: #4c566a;
    background-image: none;
}
.confirm-code-scroll scrollbar.horizontal slider {
    min-height: 4px;
    min-width: 24px;
    margin: 3px;
    border-radius: 4px;
    background-color: #4c566a;
    background-image: none;
}
.confirm-code-scroll scrollbar slider:hover {
    background-color: #556076;
}
.confirm-code-scroll > junction,
.confirm-code-scroll > junction:backdrop,
.confirm-code-scroll junction,
.confirm-code-scroll junction:backdrop {
    background-image: none;
    background-color: transparent;
    border: none;
    border-image: none;
    box-shadow: none;
}
.confirm-wrap-toggle {
    color: #fbfdf5;
    font-size: 0.9em;
    min-height: 28px;
}
.confirm-wrap-toggle:focus-visible {
    outline: 2px solid #88c0d0;
    outline-offset: 2px;
    border-radius: 4px;
}
.confirm-actions button {
    min-height: 32px;
    min-width: 88px;
    padding: 4px 14px;
    border-radius: 8px;
    font-weight: 600;
    background-image: none;
    box-shadow: none;
}
.confirm-actions button.confirm-cancel {
    background-color: #3b4252;
    color: #fdfdfd;
    border: 1px solid #5b6780;
}
.confirm-actions button.confirm-cancel:hover {
    background-color: #4c566a;
    border-color: #81a1c1;
}
.confirm-actions button.confirm-cancel:focus-visible,
.confirm-actions button.suggested-action:focus-visible {
    outline: 2px solid #88c0d0;
    outline-offset: 2px;
}
.confirm-actions button.suggested-action {
    background-color: #88c0d0;
    color: #fbfdf7;
    border: 1px solid #88c0d0;
}
.confirm-actions button.suggested-action:hover {
    background-color: #8fbcbb;
    border-color: #8fbcbb;
    color: #fbfdf1;
}
.confirm-actions button.suggested-action image,
.confirm-actions button.suggested-action label {
    color: inherit;
}
.confirm-actions button.suggested-action:disabled {
    opacity: 0.45;
}
"#;

/// Wraps `child` in a `BlurLayer` + `gtk4::Overlay` registered for `window`.
pub fn wrap_window_content(
    window: &impl IsA<gtk4::Window>,
    child: &impl IsA<gtk4::Widget>,
) -> gtk4::Overlay {
    crate::chrome_theme::register(STYLE);
    kor_ui::confirm_overlay::wrap_window_content(window, child)
}

/// Returns `true` while an in-window command confirmation overlay is open for `window`.
pub fn is_active(window: &impl IsA<gtk4::Window>) -> bool {
    kor_ui::confirm_overlay::is_active(window)
}

/// Presents the command confirmation card inside `parent`'s overlay (with background blur), or in
/// a transient window wrapped with the same card if no overlay is registered for `parent`.
pub fn present(
    parent: Option<&gtk4::Window>,
    command: &str,
    target: &str,
    done: impl FnOnce(Option<String>) + 'static,
) {
    crate::chrome_theme::register(STYLE);
    let done: ConfirmDone = Rc::new(RefCell::new(Some(Box::new(done))));
    if let Some(window) = parent {
        let cmd = command.to_string();
        let tgt = target.to_string();
        let done_for_overlay = Rc::clone(&done);
        let presented = kor_ui::confirm_overlay::present_custom(
            window,
            move |on_decision| {
                let parts = build_card(&cmd, &tgt, on_decision, true);
                let code_view_for_measure = parts.code_view.clone();
                let cmd_for_measure = cmd.clone();
                CustomOverlayCard {
                    card: parts.card.upcast(),
                    cancel: parts.cancel,
                    focus_ring: parts.focus_ring,
                    resizable_scroll: Some(parts.code_scroll),
                    resize_grip: parts.resize_grip.map(|g| g.upcast()),
                    measure_preferred_width: Some(Box::new(move || {
                        preferred_card_width(measure_text_width(
                            &code_view_for_measure,
                            &cmd_for_measure,
                        ))
                    })),
                    backdrop_classes: vec!["confirm-backdrop"],
                }
            },
            move |decision| {
                if let Some(callback) = done_for_overlay.borrow_mut().take() {
                    callback(decision);
                }
            },
        );
        if presented {
            return;
        }
    }
    let callback = done.borrow_mut().take();
    if let Some(callback) = callback {
        present_fallback_window(parent, command, target, callback);
    }
}

fn present_fallback_window(
    parent: Option<&gtk4::Window>,
    command: &str,
    target: &str,
    done: impl FnOnce(Option<String>) + 'static,
) {
    let window = gtk4::Window::builder()
        .title(text("Run command?", "Запустить команду?"))
        .modal(true)
        .resizable(true)
        .build();
    if let Some(parent) = parent {
        window.set_transient_for(Some(parent));
        window.set_destroy_with_parent(true);
    }
    crate::modal::style_window(&window, true);
    let done: ConfirmDone = Rc::new(RefCell::new(Some(Box::new(done))));
    let finish: Rc<dyn Fn(Option<String>)> = {
        let done = Rc::clone(&done);
        let window = window.clone();
        Rc::new(move |confirmed: Option<String>| {
            if let Some(callback) = done.borrow_mut().take() {
                callback(confirmed);
            }
            window.close();
        })
    };
    let CardParts {
        card,
        cancel,
        code_view,
        ..
    } = build_card(command, target, Rc::clone(&finish), false);
    let outer_scroll = gtk4::ScrolledWindow::builder()
        .child(&card)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_height(true)
        .propagate_natural_width(false)
        .build();
    window.set_child(Some(&outer_scroll));
    let avail_w = parent
        .map(|p| {
            if p.width() > 0 {
                p.width()
            } else {
                p.default_size().0
            }
        })
        .unwrap_or(0);
    let measured_w = preferred_card_width(measure_text_width(&code_view, command));
    let fallback_w = clamp_card_bounds(avail_w, 0, measured_w, (None, None)).0;
    window.set_default_width(fallback_w);
    {
        let done = Rc::clone(&done);
        window.connect_close_request(move |_| {
            if let Some(callback) = done.borrow_mut().take() {
                callback(None);
            }
            glib::Propagation::Proceed
        });
    }
    let keys = gtk4::EventControllerKey::new();
    {
        let cancel = cancel.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk4::gdk::Key::Escape {
                cancel.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);
    window.set_default_widget(Some(&cancel));
    window.present();
    cancel.grab_focus();
}

fn validate_command(command: &str) -> Result<(), &'static str> {
    if command.trim().is_empty() {
        return Err(text(
            "Command cannot be empty.",
            "Команда не может быть пустой.",
        ));
    }
    if !korterm_core::capture::transfer_text_is_allowed(command) {
        return Err(text(
            "Single-line printable command required (max 4096 bytes).",
            "Нужна однострочная печатная команда (до 4096 байт).",
        ));
    }
    Ok(())
}

fn sanitize_target_pill(target: &str) -> String {
    crate::sanitize_target_label(target)
}

struct CardParts {
    card: gtk4::Box,
    cancel: gtk4::Button,
    focus_ring: Vec<gtk4::Widget>,
    code_scroll: gtk4::ScrolledWindow,
    code_view: gtk4::TextView,
    resize_grip: Option<gtk4::DrawingArea>,
}

fn build_card(
    command: &str,
    target: &str,
    on_decision: Rc<dyn Fn(Option<String>)>,
    with_grip: bool,
) -> CardParts {
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    if with_grip {
        card.add_css_class("confirm-card");
        card.set_overflow(gtk4::Overflow::Hidden);
    }

    let inner = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    inner.add_css_class("confirm-card-inner");
    inner.set_hexpand(true);
    inner.set_vexpand(true);

    let accent = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    accent.add_css_class("confirm-accent-bar");
    inner.append(&accent);

    // Compact header: terminal badge + short title + concise subtitle.
    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let badge = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    badge.add_css_class("confirm-icon-badge");
    badge.set_hexpand(false);
    badge.set_halign(gtk4::Align::Start);
    badge.set_valign(gtk4::Align::Center);
    let badge_icon = crate::tabler_icons::named_image("korkit-tabler-terminal-2-symbolic");
    badge_icon.set_pixel_size(18);
    badge_icon.set_hexpand(true);
    badge_icon.set_halign(gtk4::Align::Center);
    badge.append(&badge_icon);
    header.append(&badge);

    let title_col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    title_col.set_hexpand(true);
    let heading = gtk4::Label::new(Some(text("Run command?", "Запустить команду?")));
    heading.set_xalign(0.0);
    heading.add_css_class("confirm-title");
    title_col.append(&heading);

    let subtitle = gtk4::Label::new(Some(text(
        "Text and one Enter go to the terminal",
        "Текст и один Enter отправятся в терминал",
    )));
    subtitle.set_xalign(0.0);
    subtitle.set_wrap(true);
    subtitle.add_css_class("confirm-subtitle");
    title_col.append(&subtitle);
    header.append(&title_col);
    inner.append(&header);

    // Target badge: only the essential pane/host identifier.
    let target_line = sanitize_target_pill(target);
    if !target_line.is_empty() {
        let target_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        target_row.add_css_class("confirm-target-pill");
        target_row.set_halign(gtk4::Align::Start);
        let dot_icon = crate::tabler_icons::named_image("korkit-tabler-terminal-symbolic");
        dot_icon.set_pixel_size(13);
        target_row.append(&dot_icon);
        let target_label = gtk4::Label::new(Some(&format!("\u{202d}{target_line}\u{202c}")));
        target_label.set_direction(gtk4::TextDirection::Ltr);
        target_label.set_xalign(0.0);
        target_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        target_label.set_max_width_chars(46);
        target_row.append(&target_label);
        inner.append(&target_row);
    }

    // Syntax-highlighted code block styled like chat markdown code blocks, unwrapped by default.
    let code_frame = gtk4::Frame::new(None);
    code_frame.add_css_class("confirm-code-frame");
    code_frame.set_hexpand(true);
    code_frame.set_vexpand(true);
    let code_col = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    code_col.set_hexpand(true);
    code_col.set_vexpand(true);

    let code_header = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    code_header.add_css_class("confirm-code-header");
    let lang_label = gtk4::Label::new(Some("shell"));
    lang_label.set_xalign(0.0);
    lang_label.set_hexpand(true);
    lang_label.add_css_class("confirm-code-lang");
    code_header.append(&lang_label);

    let copy = gtk4::Button::new();
    copy.add_css_class("confirm-copy-button");
    let copy_content = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let copy_icon = crate::tabler_icons::named_image("korkit-tabler-copy-symbolic");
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
    let code_view = gtk4::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk4::WrapMode::None)
        .accepts_tab(false)
        .left_margin(0)
        .right_margin(0)
        .top_margin(0)
        .bottom_margin(0)
        .build();
    code_view.set_direction(gtk4::TextDirection::Ltr);
    code_view.add_css_class("confirm-code-text");
    code_view.update_property(&[gtk4::accessible::Property::Label(text(
        "Command to run",
        "Команда для запуска",
    ))]);
    let code_buffer = code_view.buffer();
    code_buffer.set_text(command);
    crate::ai_markdown::apply_shell_buffer(&code_buffer);

    {
        let code_buffer = code_buffer.clone();
        let copy_text_label = copy_text.downgrade();
        let idle_label = text("Copy", "Копировать").to_string();
        let copy_gen = Rc::new(Cell::new(0u64));
        copy.connect_clicked(move |_| {
            let (start, end) = code_buffer.bounds();
            let copied = code_buffer.text(&start, &end, false);
            if let Some(display) = gtk4::gdk::Display::default() {
                display.clipboard().set_text(&copied);
                display.primary_clipboard().set_text(&copied);
            }
            if let Some(label) = copy_text_label.upgrade() {
                let gen = copy_gen.get().wrapping_add(1);
                copy_gen.set(gen);
                label.set_text(text("Copied", "Скопировано"));
                let label_weak = label.downgrade();
                let idle_label = idle_label.clone();
                let copy_gen = Rc::clone(&copy_gen);
                glib::timeout_add_local_once(Duration::from_millis(1400), move || {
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
        .child(&code_view)
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .overlay_scrolling(false)
        .propagate_natural_height(true)
        .propagate_natural_width(false)
        .hexpand(true)
        .vexpand(true)
        .min_content_width(180)
        .min_content_height(68)
        .max_content_height(220)
        .build();
    scroll.add_css_class("confirm-code-scroll");
    code_col.append(&scroll);
    code_frame.set_child(Some(&code_col));
    inner.append(&code_frame);

    // Line-wrap toggle checkbox below the code block (off by default).
    let wrap_check = gtk4::CheckButton::with_label(text("Wrap lines", "Переносить строки"));
    wrap_check.add_css_class("confirm-wrap-toggle");
    wrap_check.set_halign(gtk4::Align::Start);
    wrap_check.set_active(false);
    {
        let code_weak = code_view.downgrade();
        let scroll_weak = scroll.downgrade();
        wrap_check.connect_toggled(move |check| {
            let wrap = check.is_active();
            if let Some(code) = code_weak.upgrade() {
                code.set_wrap_mode(if wrap {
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
    inner.append(&wrap_check);

    let edit_error = gtk4::Label::new(None);
    edit_error.add_css_class("confirm-edit-error");
    edit_error.set_xalign(0.0);
    edit_error.set_wrap(true);
    edit_error.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    edit_error.set_visible(false);
    inner.append(&edit_error);

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    buttons.add_css_class("confirm-actions");
    buttons.set_halign(gtk4::Align::End);
    buttons.set_margin_top(4);

    let cancel = gtk4::Button::with_label(text("Cancel", "Отмена"));
    cancel.add_css_class("confirm-cancel");

    let run = gtk4::Button::new();
    run.add_css_class("suggested-action");
    let run_content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    run_content.set_halign(gtk4::Align::Center);
    let run_icon = crate::tabler_icons::named_image("korkit-tabler-player-play-symbolic");
    run_icon.set_pixel_size(14);
    run_content.append(&run_icon);
    run_content.append(&gtk4::Label::new(Some(text("Run", "Запустить"))));
    run.set_child(Some(&run_content));

    let sync_validation = {
        let run = run.clone();
        let edit_error = edit_error.clone();
        move |buffer: &gtk4::TextBuffer| {
            let (start, end) = buffer.bounds();
            let current = buffer.text(&start, &end, false);
            match validate_command(&current) {
                Ok(()) => {
                    run.set_sensitive(true);
                    edit_error.set_text("");
                    edit_error.set_visible(false);
                }
                Err(message) => {
                    run.set_sensitive(false);
                    edit_error.set_text(message);
                    edit_error.set_visible(true);
                }
            }
        }
    };
    sync_validation(&code_buffer);
    code_buffer.connect_changed(move |buffer| sync_validation(buffer));

    let code_keys = gtk4::EventControllerKey::new();
    code_keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let run = run.downgrade();
        code_keys.connect_key_pressed(move |_, key, _, state| {
            if matches!(key, gtk4::gdk::Key::Return | gtk4::gdk::Key::KP_Enter) {
                let ctrl_only = state.contains(gtk4::gdk::ModifierType::CONTROL_MASK)
                    && !state.intersects(
                        gtk4::gdk::ModifierType::SHIFT_MASK
                            | gtk4::gdk::ModifierType::ALT_MASK
                            | gtk4::gdk::ModifierType::SUPER_MASK
                            | gtk4::gdk::ModifierType::META_MASK
                            | gtk4::gdk::ModifierType::HYPER_MASK,
                    );
                if ctrl_only {
                    if let Some(run) = run.upgrade() {
                        if run.is_sensitive() {
                            run.emit_clicked();
                        }
                    }
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    code_view.add_controller(code_keys);

    {
        let on_decision = Rc::clone(&on_decision);
        cancel.connect_clicked(move |_| on_decision(None));
    }
    {
        let on_decision = Rc::clone(&on_decision);
        let code_buffer = code_buffer.clone();
        run.connect_clicked(move |_| {
            let (start, end) = code_buffer.bounds();
            let edited = code_buffer.text(&start, &end, false).to_string();
            if validate_command(&edited).is_err() {
                return;
            }
            on_decision(Some(edited));
        });
    }

    buttons.append(&cancel);
    buttons.append(&run);
    inner.append(&buttons);

    let grip = if with_grip {
        let grip = gtk4::DrawingArea::new();
        grip.add_css_class("confirm-resize-grip");
        grip.set_content_width(12);
        grip.set_content_height(12);
        grip.set_halign(gtk4::Align::End);
        grip.set_valign(gtk4::Align::End);
        grip.set_margin_end(4);
        grip.set_margin_bottom(4);
        grip.set_draw_func(|_, cr, w, h| {
            let color = crate::chrome_theme::active_theme()
                .from_nord_neutral(kor_theme::Rgb::new(0xc5, 0xcc, 0xd9));
            cr.set_source_rgba(
                f64::from(color.r) / 255.0,
                f64::from(color.g) / 255.0,
                f64::from(color.b) / 255.0,
                0.7,
            );
            cr.set_line_width(1.5);
            let wf = f64::from(w);
            let hf = f64::from(h);
            cr.move_to(wf - 9.0, hf - 1.5);
            cr.line_to(wf - 1.5, hf - 9.0);
            cr.move_to(wf - 5.0, hf - 1.5);
            cr.line_to(wf - 1.5, hf - 5.0);
            let _ = cr.stroke();
        });
        let card_overlay = gtk4::Overlay::new();
        card_overlay.set_hexpand(true);
        card_overlay.set_vexpand(true);
        card_overlay.set_child(Some(&inner));
        card_overlay.add_overlay(&grip);
        card.append(&card_overlay);
        Some(grip)
    } else {
        card.append(&inner);
        None
    };

    let focus_ring = vec![
        copy.upcast(),
        code_view.clone().upcast(),
        wrap_check.upcast(),
        cancel.clone().upcast(),
        run.upcast(),
    ];
    CardParts {
        card,
        cancel,
        focus_ring,
        code_scroll: scroll,
        code_view,
        resize_grip: grip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kor_theme::Rgb;
    use kor_ui::confirm_overlay::{
        ease_out_cubic, ResizeEdge, CARD_TEXT_CHROME_WIDTH, CARD_WINDOW_MARGIN, DEFAULT_CARD_WIDTH,
        MAX_AUTO_CARD_WIDTH,
    };
    use std::time::Instant;

    fn hex_rgb(hex: u32) -> Rgb {
        Rgb {
            r: (hex >> 16) as u8,
            g: (hex >> 8) as u8,
            b: hex as u8,
        }
    }

    fn extract_recolored(recolored: &str, selector: &str, prop: &str) -> Rgb {
        let block_start = recolored.find(selector).expect("selector present");
        let block_end = recolored[block_start..]
            .find('}')
            .map(|end| block_start + end)
            .expect("closing brace");
        let block = &recolored[block_start..block_end];
        let line = block
            .lines()
            .find(|line| line.trim_start().starts_with(prop))
            .expect("property present");
        let hex_pos = line.find('#').expect("hex color");
        let hex = &line[hex_pos + 1..hex_pos + 7];
        hex_rgb(u32::from_str_radix(hex, 16).expect("valid hex"))
    }

    #[test]
    fn confirm_overlay_colors_keep_text_and_icon_contrast_in_dark_and_light() {
        for theme in korterm_render::Theme::builtin() {
            let recolored = crate::chrome_theme::recolor(STYLE, &theme);
            assert!(
                recolored.contains("rgba(0, 0, 0, 0.55)"),
                "{}: card drop shadow must remain dark",
                theme.name
            );
            let card_bg = theme.from_nord_neutral(hex_rgb(0x343b49));
            let code_bg = theme.from_nord_neutral(hex_rgb(0x2e3440));
            let title_fg = extract_recolored(&recolored, ".confirm-title {", "color:");
            let subtitle_fg = extract_recolored(&recolored, ".confirm-subtitle {", "color:");
            let pill_fg = extract_recolored(&recolored, ".confirm-target-pill {", "color:");
            let lang_fg = extract_recolored(&recolored, ".confirm-code-lang {", "color:");
            let copy_fg = extract_recolored(&recolored, ".confirm-copy-button {", "color:");
            let code_fg = extract_recolored(&recolored, ".confirm-code-text {", "color:");
            let cancel_bg = theme.from_nord_neutral(hex_rgb(0x3b4252));
            let run_bg = extract_recolored(
                &recolored,
                ".confirm-actions button.suggested-action {",
                "background-color:",
            );
            let run_fg = extract_recolored(
                &recolored,
                ".confirm-actions button.suggested-action {",
                "color:",
            );
            let run_hover_bg = extract_recolored(
                &recolored,
                ".confirm-actions button.suggested-action:hover {",
                "background-color:",
            );
            let run_hover_fg = extract_recolored(
                &recolored,
                ".confirm-actions button.suggested-action:hover {",
                "color:",
            );
            let cancel_fg = extract_recolored(
                &recolored,
                ".confirm-actions button.confirm-cancel {",
                "color:",
            );
            let badge_fg = extract_recolored(&recolored, ".confirm-icon-badge {", "color:");

            assert!(
                korterm_render::contrast_ratio(title_fg, card_bg) >= 4.5,
                "{}: title contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(subtitle_fg, card_bg) >= 4.5,
                "{}: subtitle contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(pill_fg, code_bg) >= 4.5,
                "{}: target pill contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(lang_fg, code_bg) >= 4.5,
                "{}: code lang contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(copy_fg, code_bg) >= 4.5,
                "{}: copy button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(code_fg, code_bg) >= 4.5,
                "{}: code text contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(run_fg, run_bg) >= 4.5,
                "{}: run button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(run_hover_fg, run_hover_bg) >= 4.5,
                "{}: run hover button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(cancel_fg, cancel_bg) >= 4.5,
                "{}: cancel button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(badge_fg, card_bg) >= 3.0,
                "{}: badge icon contrast too low",
                theme.name
            );
        }
    }

    #[test]
    fn ease_out_cubic_is_bounded_and_monotonic() {
        assert_eq!(ease_out_cubic(-1.0), 0.0);
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_out_cubic(2.0), 1.0);
        assert!(ease_out_cubic(0.5) > 0.5);
    }

    #[test]
    fn resize_edge_hit_test_and_bounds_behave_predictably() {
        assert_eq!(
            ResizeEdge::hit_test(500.0, 300.0, 250.0, 150.0),
            ResizeEdge::None
        );
        assert_eq!(
            ResizeEdge::hit_test(500.0, 300.0, 3.0, 150.0),
            ResizeEdge::Left
        );
        assert_eq!(
            ResizeEdge::hit_test(500.0, 300.0, 497.0, 150.0),
            ResizeEdge::Right
        );
        assert_eq!(
            ResizeEdge::hit_test(500.0, 300.0, 250.0, 3.0),
            ResizeEdge::Top
        );
        assert_eq!(
            ResizeEdge::hit_test(500.0, 300.0, 250.0, 297.0),
            ResizeEdge::Bottom
        );
        assert_eq!(
            ResizeEdge::hit_test(500.0, 300.0, 485.0, 285.0),
            ResizeEdge::BottomRight
        );
        assert_eq!(preferred_card_width(0), DEFAULT_CARD_WIDTH);
        assert_eq!(preferred_card_width(120), DEFAULT_CARD_WIDTH);
        assert_eq!(preferred_card_width(600), 600 + CARD_TEXT_CHROME_WIDTH);
        assert_eq!(preferred_card_width(2000), MAX_AUTO_CARD_WIDTH);
        assert_eq!(
            clamp_card_bounds(1000, 800, DEFAULT_CARD_WIDTH, (None, None)),
            (DEFAULT_CARD_WIDTH, -1)
        );
        assert_eq!(clamp_card_bounds(1000, 800, 740, (None, None)), (740, -1));
        assert_eq!(clamp_card_bounds(640, 460, 740, (None, None)), (600, -1));
        assert_eq!(
            clamp_card_bounds(320, 360, DEFAULT_CARD_WIDTH, (None, None)),
            (280, -1)
        );
        assert_eq!(
            clamp_card_bounds(1200, 800, MAX_AUTO_CARD_WIDTH, (Some(1100), Some(500))),
            (1100, 500)
        );
        assert_eq!(
            clamp_card_bounds(800, 600, DEFAULT_CARD_WIDTH, (Some(999), Some(999))),
            (760, 560)
        );
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_confirm_overlay_blur_highlight_wrap_and_actions() {
        gtk4::init().expect("GTK display");
        crate::tabler_icons::init();
        crate::chrome_theme::set_theme(
            &korterm_render::Theme::kornord_dark(),
            crate::settings::InterfaceColors::Terminal,
        );

        let bg = gtk4::Label::new(Some("Terminal content behind overlay"));
        let window = gtk4::Window::builder()
            .title("Confirm overlay fixture")
            .default_width(640)
            .default_height(460)
            .build();
        let overlay = wrap_window_content(&window, &bg);
        window.set_child(Some(&overlay));
        window.present();

        let decision: Rc<RefCell<Option<Option<String>>>> = Rc::new(RefCell::new(None));
        let cmd = "echo 'hello world' && ls -la /var/log/syslog | grep -E 'warn|err' --color=never";
        {
            let decision = Rc::clone(&decision);
            present(Some(&window), cmd, "local · session 7", move |ok| {
                *decision.borrow_mut() = Some(ok);
            });
        }

        // Wait briefly for map/focus idle.
        let until = Instant::now() + Duration::from_millis(60);
        while Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }

        // No separate modal toplevel window should be opened when host overlay is registered.
        assert_eq!(gtk4::Window::list_toplevels().len(), 1);
        assert!(is_active(&window));

        let mut card: Option<gtk4::Widget> = None;
        let mut code_view: Option<gtk4::TextView> = None;
        let mut wrap_check: Option<gtk4::CheckButton> = None;
        let mut edit_error: Option<gtk4::Label> = None;
        let mut cancel_btn: Option<gtk4::Button> = None;
        let mut run_btn: Option<gtk4::Button> = None;
        fn walk(widget: &gtk4::Widget, f: &mut impl FnMut(&gtk4::Widget)) {
            if widget.has_css_class("confirm-backdrop") && !widget.is_visible() {
                return;
            }
            f(widget);
            let mut child = widget.first_child();
            while let Some(current) = child {
                walk(&current, f);
                child = current.next_sibling();
            }
        }
        walk(overlay.upcast_ref(), &mut |w| {
            if w.has_css_class("confirm-card") {
                card = Some(w.clone());
            }
            if w.has_css_class("confirm-code-text") {
                code_view = w.clone().downcast::<gtk4::TextView>().ok();
            }
            if w.has_css_class("confirm-wrap-toggle") {
                wrap_check = w.clone().downcast::<gtk4::CheckButton>().ok();
            }
            if w.has_css_class("confirm-edit-error") {
                edit_error = w.clone().downcast::<gtk4::Label>().ok();
            }
            if w.has_css_class("confirm-cancel") {
                cancel_btn = w.clone().downcast::<gtk4::Button>().ok();
            }
            if w.has_css_class("suggested-action") {
                run_btn = w.clone().downcast::<gtk4::Button>().ok();
            }
        });

        let card = card.expect("confirm card overlay");
        let code_view = code_view.expect("code view");
        let wrap_check = wrap_check.expect("wrap checkbox");
        let edit_error = edit_error.expect("edit error label");
        let cancel_btn = cancel_btn.expect("cancel button");
        let run_btn = run_btn.expect("run button");
        let code_scroll = code_view
            .ancestor(gtk4::ScrolledWindow::static_type())
            .and_downcast::<gtk4::ScrolledWindow>()
            .expect("code scroll");
        let until = Instant::now() + Duration::from_secs(5);
        while code_scroll.height() < 68 && Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }

        assert!(card.is_visible());
        let buf = code_view.buffer();
        let (start, end) = buf.bounds();
        assert_eq!(buf.text(&start, &end, false), cmd);
        let mut has_syntax_tag = false;
        let mut iter = start;
        while iter.offset() < end.offset() {
            if !iter.tags().is_empty() {
                has_syntax_tag = true;
                break;
            }
            if !iter.forward_char() {
                break;
            }
        }
        assert!(
            has_syntax_tag,
            "shell syntax highlight tags must be applied"
        );
        assert_eq!(
            code_view.wrap_mode(),
            gtk4::WrapMode::None,
            "long commands must not wrap by default"
        );
        assert!(!wrap_check.is_active());

        let scroll = code_view
            .ancestor(gtk4::ScrolledWindow::static_type())
            .and_downcast::<gtk4::ScrolledWindow>()
            .expect("code scroll");
        assert_eq!(scroll.hscrollbar_policy(), gtk4::PolicyType::Automatic);
        let unwrapped_card_width = card.width();
        let max_on_640 = (640 - CARD_WINDOW_MARGIN).min(MAX_AUTO_CARD_WIDTH);
        assert!(
            unwrapped_card_width >= DEFAULT_CARD_WIDTH && unwrapped_card_width <= max_on_640 + 2,
            "card should adapt within window bounds: {unwrapped_card_width}"
        );
        assert!(
            scroll.height() >= 68,
            "unwrapped code block needs enough height for horizontal scrollbar: {}",
            scroll.height()
        );
        let vadj = scroll.vadjustment();
        assert!(
            !scroll.vscrollbar().is_child_visible() && vadj.upper() <= vadj.page_size() + 0.5,
            "one-line unwrapped command must not show vertical scrollbar (upper={}, page={})",
            vadj.upper(),
            vadj.page_size()
        );

        wrap_check.set_active(true);
        let until = Instant::now() + Duration::from_millis(40);
        while Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            code_view.wrap_mode(),
            gtk4::WrapMode::WordChar,
            "Wrap lines checkbox must enable wrapping"
        );
        assert_eq!(scroll.hscrollbar_policy(), gtk4::PolicyType::Never);
        assert!(
            (card.width() - unwrapped_card_width).abs() <= 2,
            "toggling Wrap lines must not stretch card width ({unwrapped_card_width} -> {})",
            card.width()
        );

        // Invalid / empty or multiline edits disable Run and show inline error; restoring valid text re-enables it.
        assert!(run_btn.is_sensitive());
        buf.set_text("a\nb");
        assert!(!run_btn.is_sensitive());
        assert!(edit_error.is_visible());
        buf.set_text("   ");
        assert!(!run_btn.is_sensitive());
        assert!(edit_error.is_visible());
        buf.set_text(cmd);
        assert!(run_btn.is_sensitive());

        // Cancel button starts focused and closes overlay with None.
        cancel_btn.emit_clicked();
        assert_eq!(decision.borrow_mut().take(), Some(None));
        assert!(!is_active(&window));
        while glib::MainContext::default().iteration(false) {}

        // Present again on a small 320x360 window, edit command text, and confirm Run returns edited command.
        window.set_default_size(320, 360);
        *decision.borrow_mut() = None;
        {
            let decision = Rc::clone(&decision);
            present(Some(&window), "uname -a", "local · session 7", move |ok| {
                *decision.borrow_mut() = Some(ok);
            });
        }
        let mut second_view: Option<gtk4::TextView> = None;
        let mut second_run: Option<gtk4::Button> = None;
        walk(overlay.upcast_ref(), &mut |w| {
            if w.has_css_class("confirm-code-text") {
                second_view = w.clone().downcast::<gtk4::TextView>().ok();
            }
            if w.has_css_class("suggested-action") {
                second_run = w.clone().downcast::<gtk4::Button>().ok();
            }
        });
        let second_view = second_view.expect("second code view");
        second_view.buffer().set_text("uname -sr");
        let second_run = second_run.expect("second run button");
        assert!(second_run.is_visible());
        second_run.emit_clicked();
        assert_eq!(
            decision.borrow_mut().take(),
            Some(Some("uname -sr".to_string()))
        );
        while glib::MainContext::default().iteration(false) {}

        // Present a third time and dismiss via Escape key without touching destroyed controllers.
        *decision.borrow_mut() = None;
        {
            let decision = Rc::clone(&decision);
            present(Some(&window), "whoami", "local · session 7", move |ok| {
                *decision.borrow_mut() = Some(ok);
            });
        }
        assert!(is_active(&window));
        kor_ui::confirm_overlay::dismiss(&window);
        assert_eq!(decision.borrow_mut().take(), Some(None));
        assert!(!is_active(&window));
        while glib::MainContext::default().iteration(false) {}

        // Wide window dynamic sizing: short stays compact, medium expands, huge caps at max auto width.
        window.set_default_size(1200, 460);
        // A window manager may ignore a default-size change on a mapped window; a minimum size
        // request on the content makes GTK ask for the larger window explicitly.
        overlay.set_size_request(1200, 460);
        let until = Instant::now() + Duration::from_secs(2);
        while overlay.width() < 1100 && Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            overlay.width() >= 1100,
            "window did not grow to the wide size: overlay {}x{}, window {}x{}",
            overlay.width(),
            overlay.height(),
            window.width(),
            window.height()
        );
        let measure_presented_width = |sample: &str| {
            *decision.borrow_mut() = None;
            {
                let decision = Rc::clone(&decision);
                present(Some(&window), sample, "local · session 7", move |ok| {
                    *decision.borrow_mut() = Some(ok);
                });
            }
            // Wait for the card to be allocated and its width to stop changing; a fixed delay
            // sampled the width before allocation (0) on a slow desktop.
            let find_card = || {
                let mut active_card: Option<gtk4::Widget> = None;
                walk(overlay.upcast_ref(), &mut |w| {
                    if w.has_css_class("confirm-card") {
                        active_card = Some(w.clone());
                    }
                });
                active_card.map_or(0, |card| card.width())
            };
            let deadline = Instant::now() + Duration::from_secs(3);
            let (mut width, mut stable_since) = (0, Instant::now());
            while Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
                let current = find_card();
                if current != width {
                    width = current;
                    stable_since = Instant::now();
                } else if width > 0 && stable_since.elapsed() >= Duration::from_millis(80) {
                    break;
                }
            }
            assert!(width > 0, "confirm card was never allocated");
            kor_ui::confirm_overlay::dismiss(&window);
            assert_eq!(decision.borrow_mut().take(), Some(None));
            while glib::MainContext::default().iteration(false) {}
            width
        };
        let short_w = measure_presented_width("whoami");
        assert!(
            short_w <= DEFAULT_CARD_WIDTH + 2,
            "short command should stay compact: {short_w}"
        );
        let medium_w = measure_presented_width(cmd);
        assert!(
            medium_w > DEFAULT_CARD_WIDTH && medium_w <= MAX_AUTO_CARD_WIDTH + 2,
            "medium command should widen up to max auto width: {medium_w}"
        );
        let huge_cmd = format!("echo {}", "a".repeat(300));
        let huge_w = measure_presented_width(&huge_cmd);
        assert!(
            huge_w <= MAX_AUTO_CARD_WIDTH + 2,
            "huge command must stay capped at max auto width: {huge_w}"
        );

        window.close();
    }
}
