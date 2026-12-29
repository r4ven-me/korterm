//! Restricted Markdown rendering for assistant messages. It deliberately supports a small,
//! readable subset and never interprets arbitrary HTML.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;

struct ThemedLabel {
    label: glib::WeakRef<gtk4::Label>,
    source: String,
    language: Option<String>,
    isolate_ltr: bool,
}

pub type CommandAction = Box<dyn Fn(&gtk4::Button)>;

thread_local! {
    static THEMED_LABELS: std::cell::RefCell<Vec<ThemedLabel>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static THEMED_BUFFERS: std::cell::RefCell<Vec<glib::WeakRef<gtk4::TextBuffer>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn track_theme(label: &gtk4::Label, source: &str, language: Option<&str>, isolate_ltr: bool) {
    THEMED_LABELS.with_borrow_mut(|labels| {
        labels.retain(|entry| entry.label.upgrade().is_some());
        labels.push(ThemedLabel {
            label: label.downgrade(),
            source: source.to_owned(),
            language: language.map(str::to_owned),
            isolate_ltr,
        });
    });
}

fn is_bidi_override(ch: char) -> bool {
    matches!(
        ch,
        '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

fn contains_rtl_char(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch,
            '\u{0590}'..='\u{08ff}'
                | '\u{fb1d}'..='\u{fdff}'
                | '\u{fe70}'..='\u{fefc}'
                | '\u{10800}'..='\u{10fff}'
                | '\u{1e800}'..='\u{1efff}'
        )
    })
}

fn needs_ltr_isolation(text: &str) -> bool {
    contains_rtl_char(text) || text.chars().any(is_bidi_override)
}

fn wrap_ltr_lines(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            let clean: String = line.chars().filter(|ch| !is_bidi_override(*ch)).collect();
            format!("\u{202d}{clean}\u{202c}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_code_label(
    label: &gtk4::Label,
    language: &str,
    source: &str,
    isolate_ltr: bool,
    theme: &korterm_render::Theme,
) {
    if isolate_ltr {
        label.set_direction(gtk4::TextDirection::Ltr);
    }
    match crate::ai_highlight::markup(language, source, theme) {
        Some(markup) => {
            label.set_use_markup(true);
            if isolate_ltr {
                label.set_markup(&wrap_ltr_lines(&markup));
            } else {
                label.set_markup(&markup);
            }
        }
        None => {
            label.set_use_markup(false);
            if isolate_ltr {
                label.set_text(&wrap_ltr_lines(source));
            } else {
                label.set_text(source);
            }
        }
    }
}

/// Applies syntax-highlighted shell markup to `label` and keeps its colours synced with the terminal theme.
pub fn apply_shell_code(label: &gtk4::Label, command: &str, isolate_ltr: bool) {
    let theme = crate::chrome_theme::terminal_theme();
    render_code_label(label, "shell", command, isolate_ltr, &theme);
    track_theme(label, command, Some("shell"), isolate_ltr);
}

fn ensure_shell_tag(
    buffer: &gtk4::TextBuffer,
    kind: crate::ai_highlight::Kind,
    rgb: alacritty_terminal::vte::ansi::Rgb,
) -> gtk4::TextTag {
    let name = format!("korterm-shell-{kind:?}");
    let color = format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b);
    let table = buffer.tag_table();
    if let Some(tag) = table.lookup(&name) {
        tag.set_foreground(Some(&color));
        return tag;
    }
    let tag = gtk4::TextTag::builder()
        .name(&name)
        .foreground(&color)
        .build();
    table.add(&tag);
    tag
}

const KIND_COUNT: usize = 13;
/// Synchronous highlighting threshold (in characters) so huge scripts stay responsive while
/// typing; above this, live edits debounce briefly.
const SYNC_HIGHLIGHT_CHARS: i32 = 16_384;

fn kind_index(kind: crate::ai_highlight::Kind) -> usize {
    use crate::ai_highlight::Kind;
    match kind {
        Kind::Plain => 0,
        Kind::Comment => 1,
        Kind::String => 2,
        Kind::Number => 3,
        Kind::Keyword => 4,
        Kind::Function => 5,
        Kind::Variable => 6,
        Kind::Flag => 7,
        Kind::Key => 8,
        Kind::Type => 9,
        Kind::Added => 10,
        Kind::Removed => 11,
        Kind::Hunk => 12,
    }
}

fn tag_for_kind<'a>(
    buffer: &gtk4::TextBuffer,
    theme: &korterm_render::Theme,
    tags: &'a mut [Option<gtk4::TextTag>; KIND_COUNT],
    kind: crate::ai_highlight::Kind,
) -> Option<&'a gtk4::TextTag> {
    let idx = kind_index(kind);
    if tags[idx].is_none() {
        let rgb = crate::ai_highlight::token_color(kind, theme)?;
        tags[idx] = Some(ensure_shell_tag(buffer, kind, rgb));
    }
    tags[idx].as_ref()
}

fn highlight_shell_buffer(buffer: &gtk4::TextBuffer, theme: &korterm_render::Theme) {
    let (start, end) = buffer.bounds();
    let text = buffer.text(&start, &end, true);
    buffer.remove_all_tags(&start, &end);
    let mut tags: [Option<gtk4::TextTag>; KIND_COUNT] = std::array::from_fn(|_| None);
    let mut start_iter = start;
    let mut end_iter = start_iter;
    for (kind, piece) in crate::ai_highlight::shell_tokens(&text) {
        let chars = piece.chars().count() as i32;
        if chars <= 0 {
            continue;
        }
        end_iter.forward_chars(chars);
        if let Some(tag) = tag_for_kind(buffer, theme, &mut tags, kind) {
            buffer.apply_tag(tag, &start_iter, &end_iter);
        }
        start_iter = end_iter;
    }
}

/// Applies live shell syntax highlighting to an editable `TextBuffer` and keeps colours synced
/// with the active theme.
pub fn apply_shell_buffer(buffer: &gtk4::TextBuffer) {
    highlight_shell_buffer(buffer, &crate::chrome_theme::active_theme());
    let already_attached = THEMED_BUFFERS.with_borrow_mut(|buffers| {
        buffers.retain(|entry| entry.upgrade().is_some());
        if buffers
            .iter()
            .any(|entry| entry.upgrade().as_ref() == Some(buffer))
        {
            true
        } else {
            buffers.push(buffer.downgrade());
            false
        }
    });
    if already_attached {
        return;
    }
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    buffer.connect_changed(move |buffer| {
        if let Some(id) = pending.borrow_mut().take() {
            id.remove();
        }
        if buffer.char_count() <= SYNC_HIGHLIGHT_CHARS {
            highlight_shell_buffer(buffer, &crate::chrome_theme::active_theme());
            return;
        }
        let weak = buffer.downgrade();
        let pending_slot = Rc::clone(&pending);
        let id = glib::timeout_add_local_once(Duration::from_millis(50), move || {
            *pending_slot.borrow_mut() = None;
            if let Some(buffer) = weak.upgrade() {
                highlight_shell_buffer(&buffer, &crate::chrome_theme::active_theme());
            }
        });
        *pending.borrow_mut() = Some(id);
    });
}

/// Pango colours must update alongside CSS when the terminal or desktop theme changes.
pub fn refresh_theme() {
    // Assistant labels follow the terminal palette, while editable shell buffers (confirmation,
    // paste and settings dialogs) keep the active interface theme.
    let label_theme = crate::chrome_theme::terminal_theme();
    let buffer_theme = crate::chrome_theme::active_theme();
    let live = THEMED_LABELS.with_borrow_mut(|labels| {
        labels.retain(|entry| entry.label.upgrade().is_some());
        labels
            .iter()
            .filter_map(|entry| {
                entry.label.upgrade().map(|label| {
                    (
                        label,
                        entry.source.clone(),
                        entry.language.clone(),
                        entry.isolate_ltr,
                    )
                })
            })
            .collect::<Vec<_>>()
    });
    for (label, source, language, isolate_ltr) in live {
        if let Some(language) = language {
            render_code_label(&label, &language, &source, isolate_ltr, &label_theme);
        } else {
            label.set_markup(&inline_markup(&source));
        }
    }
    let live_buffers = THEMED_BUFFERS.with_borrow_mut(|buffers| {
        buffers.retain(|entry| entry.upgrade().is_some());
        buffers
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .collect::<Vec<_>>()
    });
    for buffer in live_buffers {
        highlight_shell_buffer(&buffer, &buffer_theme);
    }
}

/// Clear old selections on outside clicks without consuming the click or breaking text dragging.
pub fn clear_selection_except(widget: &gtk4::Widget, picked: Option<&gtk4::Widget>) {
    if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
        if label.is_selectable()
            && !picked.is_some_and(|picked| picked == widget || picked.is_ancestor(widget))
        {
            label.select_region(0, 0);
        }
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        clear_selection_except(&widget, picked);
        child = widget.next_sibling();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Block {
    Heading(u8, String),
    Paragraph(String),
    List(Vec<(usize, String)>),
    Quote(String),
    Code { language: String, text: String },
}

/// Builds a selectable GTK representation of the supported Markdown subset.
pub fn widget(source: &str) -> gtk4::Box {
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    column.add_css_class("ai-markdown");
    column.set_spacing(8);
    for block in parse(source) {
        match block {
            Block::Heading(level, text) => {
                let label = rich_label(&text);
                label.add_css_class(if level <= 2 { "title-4" } else { "heading" });
                label.set_margin_top(4);
                label.set_margin_bottom(1);
                column.append(&label);
            }
            Block::Paragraph(text) => {
                let label = rich_label(&text);
                label.add_css_class("ai-markdown-paragraph");
                column.append(&label);
            }
            Block::List(items) => {
                let list = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
                list.add_css_class("ai-markdown-list");
                for (depth, item) in items {
                    let label = rich_label(&format!("• {item}"));
                    label.add_css_class("ai-markdown-list-item");
                    label.set_margin_start(8 + (depth.min(4) as i32 * 16));
                    list.append(&label);
                }
                column.append(&list);
            }
            Block::Quote(text) => {
                let label = rich_label(&text);
                label.add_css_class("dim-label");
                label.add_css_class("ai-markdown-quote");
                label.set_margin_start(10);
                label.set_margin_end(8);
                column.append(&label);
            }
            Block::Code { language, text } => column.append(&code_block(&language, &text)),
        }
    }
    column
}

/// Model output with explicit Copy, Insert, Run and Save actions.
pub fn command_card(
    suggestion: &korterm_ai::CommandSuggestion,
    environment: &str,
    add_quick: impl Fn() + 'static,
    insert: Option<CommandAction>,
    run: Option<CommandAction>,
) -> gtk4::Widget {
    let command = &suggestion.command;
    let frame = gtk4::Frame::new(None);
    frame.add_css_class("ai-command-card");
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    column.set_margin_top(8);
    column.set_margin_bottom(8);
    column.set_margin_start(8);
    column.set_margin_end(8);

    let header_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    header_row.add_css_class("ai-command-header");
    let target = gtk4::Label::new(Some(environment));
    target.set_xalign(0.0);
    target.set_hexpand(true);
    target.set_valign(gtk4::Align::Center);
    target.set_wrap(true);
    target.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    target.set_width_chars(1);
    target.add_css_class("dim-label");
    header_row.append(&target);

    let quick_button = icon_button(
        "korterm-tabler-plus-symbolic",
        crate::i18n::text("Save", "Сохранить"),
        crate::i18n::text(
            "Review and save this command in the quick commands list.",
            "Проверить и сохранить команду в список быстрых команд.",
        ),
    );
    quick_button.add_css_class("ai-quick-button");
    quick_button.set_valign(gtk4::Align::Start);
    quick_button.connect_clicked(move |_| add_quick());
    if let Some(label) = quick_button
        .child()
        .and_then(|content| content.last_child())
    {
        label.set_visible(false);
    }
    header_row.append(&quick_button);
    column.append(&header_row);

    let code = gtk4::Label::new(None);
    code.set_xalign(0.0);
    code.set_selectable(true);
    code.set_wrap(true);
    code.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    code.set_width_chars(1);
    code.set_direction(gtk4::TextDirection::Ltr);
    code.add_css_class("monospace");
    code.add_css_class("ai-command-code");
    apply_shell_code(&code, command, needs_ltr_isolation(command));
    column.append(&code);

    let details = gtk4::Expander::new(Some(crate::i18n::text("Details", "Подробности")));
    details.set_valign(gtk4::Align::Center);
    let metadata = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    metadata.add_css_class("ai-command-details");
    for value in std::iter::once(suggestion.purpose.as_str())
        .chain(suggestion.risks.iter().map(String::as_str))
        .filter(|value| !value.is_empty())
    {
        let label = gtk4::Label::new(Some(value));
        label.set_xalign(0.0);
        label.set_selectable(true);
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_width_chars(1);
        metadata.append(&label);
    }
    metadata.set_visible(false);
    if metadata.first_child().is_none() {
        details.set_visible(false);
    }
    {
        let metadata_weak = metadata.downgrade();
        details.connect_expanded_notify(move |expander| {
            if let Some(metadata) = metadata_weak.upgrade() {
                metadata.set_visible(expander.is_expanded());
            }
        });
    }

    // Keep details toggle and command actions in one row; expanded details render below across full width.
    let details_actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    details_actions.append(&details);
    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    actions.set_hexpand(true);
    actions.set_halign(gtk4::Align::End);
    actions.set_valign(gtk4::Align::Center);
    let copy = icon_button(
        "korterm-tabler-copy-symbolic",
        crate::i18n::text("Copy", "Копировать"),
        crate::i18n::text(COPY_TIP.0, COPY_TIP.1),
    );
    copy.add_css_class("ai-copy-button");
    let copied = command.to_string();
    copy.connect_clicked(move |button| {
        if let Some(display) = gtk4::gdk::Display::default() {
            display.clipboard().set_text(&copied);
            display.primary_clipboard().set_text(&copied);
        }
        button.set_tooltip_text(Some(crate::i18n::text("Copied", "Скопировано")));
        let button = button.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1400), move || {
            let Some(button) = button.upgrade() else {
                return;
            };
            button.set_tooltip_text(Some(crate::i18n::text(COPY_TIP.0, COPY_TIP.1)));
        });
    });
    actions.append(&copy);
    if let Some(insert) = insert {
        let button = icon_button(
            "korterm-tabler-arrow-down-symbolic",
            crate::i18n::text("Insert", "Вставить"),
            crate::i18n::text(
                "Insert this text into the bound terminal without Enter.",
                "Вставить этот текст в привязанный терминал без Enter.",
            ),
        );
        button.add_css_class("ai-insert-button");
        button.connect_clicked(move |button| insert(button));
        actions.append(&button);
    }
    if let Some(run) = run {
        let button = icon_button(
            "korterm-tabler-player-play-symbolic",
            crate::i18n::text("Run", "Запустить"),
            crate::i18n::text(
                "Send this text and one Enter to the bound terminal.",
                "Передать этот текст и один Enter в привязанный терминал.",
            ),
        );
        button.add_css_class("ai-run-button");
        button.connect_clicked(move |button| run(button));
        actions.append(&button);
    }
    // Start compact so the card never widens narrow side panels before its first allocation.
    let mut child = actions.first_child();
    while let Some(widget) = child {
        if let Some(label) = widget
            .downcast_ref::<gtk4::Button>()
            .and_then(|button| button.child())
            .and_then(|content| content.last_child())
        {
            label.set_visible(false);
        }
        child = widget.next_sibling();
    }
    details_actions.append(&actions);
    column.append(&details_actions);
    column.append(&metadata);
    // GtkWidget has no "width" property to notify on, so the frame width is checked once per
    // frame. Labels start hidden and reveal only when the card is at least COMPACT_CARD_WIDTH wide.
    let actions_weak = actions.downgrade();
    let quick_weak = quick_button.downgrade();
    let compact = std::cell::Cell::new(true);
    frame.add_tick_callback(move |frame, _| {
        let Some(actions) = actions_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let width = frame.width();
        if width <= 0 {
            return glib::ControlFlow::Continue;
        }
        let narrow = width < COMPACT_CARD_WIDTH;
        if compact.replace(narrow) != narrow {
            let mut child = actions.first_child();
            while let Some(widget) = child {
                if let Some(label) = widget
                    .downcast_ref::<gtk4::Button>()
                    .and_then(|button| button.child())
                    .and_then(|content| content.last_child())
                {
                    label.set_visible(!narrow);
                }
                child = widget.next_sibling();
            }
            if let Some(quick) = quick_weak.upgrade() {
                if let Some(label) = quick.child().and_then(|content| content.last_child()) {
                    label.set_visible(!narrow);
                }
            }
        }
        glib::ControlFlow::Continue
    });
    frame.set_child(Some(&column));
    frame.upcast()
}

/// Width of a command card, in pixels, below which its buttons show only icons.
const COMPACT_CARD_WIDTH: i32 = 440;

const COPY_TIP: (&str, &str) = (
    "Copies the exact command text to the clipboard. Nothing is run.",
    "Копирует точный текст команды в буфер обмена. Ничего не запускается.",
);

fn icon_button(icon: &str, label: &str, tooltip: &str) -> gtk4::Button {
    let button = gtk4::Button::new();
    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    content.append(&crate::tabler_icons::named_image(icon));
    content.append(&gtk4::Label::new(Some(label)));
    button.set_child(Some(&content));
    button.update_property(&[gtk4::accessible::Property::Label(label)]);
    crate::chrome::set_tooltip(&button, tooltip);
    button
}

fn rich_label(text: &str) -> gtk4::Label {
    let label = gtk4::Label::new(None);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    label.set_width_chars(1);
    label.set_selectable(true);
    label.set_use_markup(true);
    label.set_markup(&inline_markup(text));
    track_theme(&label, text, None, false);
    label
}

fn code_block(language: &str, text: &str) -> gtk4::Widget {
    let language_name = language.to_string();
    let frame = gtk4::Frame::new(None);
    frame.add_css_class("ai-markdown-code");
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    column.set_margin_top(6);
    column.set_margin_bottom(6);
    column.set_margin_start(8);
    column.set_margin_end(8);

    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let language = gtk4::Label::new((!language.is_empty()).then_some(language));
    language.set_xalign(0.0);
    language.set_hexpand(true);
    language.set_width_chars(1);
    language.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    language.add_css_class("dim-label");
    header.append(&language);
    let copy = gtk4::Button::with_label(crate::i18n::text("Copy", "Копировать"));
    copy.add_css_class("flat");
    let copied = text.to_string();
    let copy_label = crate::i18n::text("Copy", "Копировать").to_string();
    copy.connect_clicked(move |button| {
        if let Some(display) = gtk4::gdk::Display::default() {
            display.clipboard().set_text(&copied);
            display.primary_clipboard().set_text(&copied);
        }
        let copy_label = copy_label.clone();
        button.set_label(crate::i18n::text("Copied", "Скопировано"));
        let button = button.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1400), move || {
            let Some(button) = button.upgrade() else {
                return;
            };
            button.set_label(&copy_label);
        });
    });
    header.append(&copy);
    column.append(&header);

    let code = gtk4::Label::new(None);
    render_code_label(
        &code,
        &language_name,
        text,
        false,
        &crate::chrome_theme::terminal_theme(),
    );
    code.set_xalign(0.0);
    code.set_yalign(0.0);
    code.set_selectable(true);
    code.set_wrap(false);
    code.add_css_class("monospace");
    code.add_css_class("ai-markdown-code-text");
    track_theme(&code, text, Some(&language_name), false);
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&code)
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vscrollbar_policy(gtk4::PolicyType::Never)
        .max_content_height(320)
        .propagate_natural_height(true)
        .build();
    column.append(&scroll);
    frame.set_child(Some(&column));
    frame.upcast()
}

fn parse(source: &str) -> Vec<Block> {
    let lines: Vec<&str> = source.lines().collect();
    let mut blocks = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        if line.trim().is_empty() {
            at += 1;
            continue;
        }
        if let Some(fence) = line.trim_start().strip_prefix("```") {
            let language = fence.trim().to_string();
            at += 1;
            let start = at;
            while at < lines.len() && !lines[at].trim_start().starts_with("```") {
                at += 1;
            }
            blocks.push(Block::Code {
                language,
                text: lines[start..at].join("\n"),
            });
            if at < lines.len() {
                at += 1;
            }
            continue;
        }
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            blocks.push(Block::Heading(
                hashes as u8,
                trimmed[hashes + 1..].to_string(),
            ));
            at += 1;
            continue;
        }
        if is_list_item(trimmed) {
            let mut items = Vec::new();
            while at < lines.len() {
                let raw = lines[at];
                let leading = raw.len() - raw.trim_start().len();
                let trimmed = raw.trim_start();
                if !is_list_item(trimmed) || !leading.is_multiple_of(2) {
                    break;
                }
                items.push((leading / 2, strip_list_marker(trimmed).to_string()));
                at += 1;
            }
            blocks.push(Block::List(items));
            continue;
        }
        if trimmed.starts_with('>') {
            let mut quote = Vec::new();
            while at < lines.len() && lines[at].trim_start().starts_with('>') {
                quote.push(lines[at].trim_start()[1..].trim_start());
                at += 1;
            }
            blocks.push(Block::Quote(quote.join("\n")));
            continue;
        }
        let start = at;
        at += 1;
        while at < lines.len()
            && !lines[at].trim().is_empty()
            && !starts_block(lines[at].trim_start())
        {
            at += 1;
        }
        blocks.push(Block::Paragraph(lines[start..at].join("\n")));
    }
    blocks
}

fn starts_block(line: &str) -> bool {
    line.starts_with("```") || line.starts_with('>') || is_list_item(line) || {
        let hashes = line.chars().take_while(|ch| *ch == '#').count();
        (1..=6).contains(&hashes) && line[hashes..].starts_with(' ')
    }
}

fn is_list_item(line: &str) -> bool {
    line.starts_with("- ")
        || line.starts_with("* ")
        || line.split_once(". ").is_some_and(|(number, _)| {
            !number.is_empty() && number.chars().all(|ch| ch.is_ascii_digit())
        })
}

fn strip_list_marker(line: &str) -> &str {
    if line.starts_with("- ") || line.starts_with("* ") {
        return &line[2..];
    }
    line.split_once(". ").map_or(line, |(_, item)| item)
}

fn inline_markup(source: &str) -> String {
    inline_markup_with_theme(source, &crate::chrome_theme::terminal_theme())
}

fn inline_markup_with_theme(source: &str, theme: &korterm_render::Theme) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut output = String::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '*' && chars.get(at + 1) == Some(&'*') {
            if let Some(end) = chars[at + 2..]
                .windows(2)
                .position(|pair| pair == ['*', '*'])
            {
                let text: String = chars[at + 2..at + 2 + end].iter().collect();
                output.push_str("<b>");
                output.push_str(&gtk4::glib::markup_escape_text(&text));
                output.push_str("</b>");
                at += end + 4;
                continue;
            }
        }
        if chars[at] == '*' {
            if let Some(end) = chars[at + 1..].iter().position(|ch| *ch == '*') {
                let text: String = chars[at + 1..at + 1 + end].iter().collect();
                output.push_str("<i>");
                output.push_str(&gtk4::glib::markup_escape_text(&text));
                output.push_str("</i>");
                at += end + 2;
                continue;
            }
        }
        if chars[at] == '`' {
            if let Some(end) = chars[at + 1..].iter().position(|ch| *ch == '`') {
                let text: String = chars[at + 1..at + 1 + end].iter().collect();
                let fg = theme.foreground;
                output.push_str(&format!(
                    "<span font_family=\"monospace\" foreground=\"#{:02x}{:02x}{:02x}\">",
                    fg.r, fg.g, fg.b,
                ));
                output.push_str(&gtk4::glib::markup_escape_text(&text));
                output.push_str("</span>");
                at += end + 2;
                continue;
            }
        }
        if chars[at] == '[' {
            if let Some(close) = chars[at + 1..].iter().position(|ch| *ch == ']') {
                let close = at + 1 + close;
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close + 2..].iter().position(|ch| *ch == ')') {
                        let end = close + 2 + end;
                        let label: String = chars[at + 1..close].iter().collect();
                        let url: String = chars[close + 2..end].iter().collect();
                        if safe_link(&url) {
                            output.push_str("<a href=\"");
                            output.push_str(&gtk4::glib::markup_escape_text(&url));
                            output.push_str("\"><b><u>");
                            output.push_str(&gtk4::glib::markup_escape_text(&label));
                            output.push_str("</u></b></a>");
                            at = end + 1;
                            continue;
                        }
                    }
                }
            }
        }
        let mut text = String::new();
        text.push(chars[at]);
        output.push_str(&gtk4::glib::markup_escape_text(&text));
        at += 1;
    }
    output
}

fn safe_link(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_command_button_uses_unified_hover_preview() {
        gtk4::init().unwrap();
        let button = icon_button(
            "korterm-tabler-copy-symbolic",
            "Copy",
            "Copies the command. Nothing is run.",
        );
        assert!(!button.has_tooltip());
        assert_eq!(
            button.tooltip_text().as_deref(),
            Some("Copies the command. Nothing is run.")
        );
        button.set_tooltip_text(Some("Updated"));
        assert!(!button.has_tooltip());
        assert_eq!(button.tooltip_text().as_deref(), Some("Updated"));
        button.set_sensitive(false);
        assert!(!button.has_tooltip());
        button.set_sensitive(true);
        assert!(!button.has_tooltip());
    }

    #[test]
    fn parses_supported_blocks_and_keeps_html_as_text() {
        let blocks =
            parse("# Result\n\n- one\n- two\n\n> note\n\n```sh\necho ok\n```\n\n<b>not html</b>");
        assert_eq!(blocks[0], Block::Heading(1, "Result".to_string()));
        assert_eq!(
            blocks[1],
            Block::List(vec![(0, "one".to_string()), (0, "two".to_string())])
        );
        assert_eq!(blocks[2], Block::Quote("note".to_string()));
        assert_eq!(
            blocks[3],
            Block::Code {
                language: "sh".to_string(),
                text: "echo ok".to_string()
            }
        );
        assert_eq!(blocks[4], Block::Paragraph("<b>not html</b>".to_string()));
    }

    #[test]
    fn parses_nested_lists_with_stable_indentation() {
        assert_eq!(
            parse("- outer\n  - inner\n    1. deepest")[0],
            Block::List(vec![
                (0, "outer".to_string()),
                (1, "inner".to_string()),
                (2, "deepest".to_string()),
            ])
        );
    }

    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn markdown_widget_groups_blocks_with_stable_classes() {
        gtk4::init().expect("GTK display");
        let widget = widget("# Title\n\nText\n\n> quote\n\n```sh\necho ok\n```");
        assert!(widget.has_css_class("ai-markdown"));
        assert_eq!(widget.spacing(), 8);
        assert!(widget
            .first_child()
            .is_some_and(|child| child.has_css_class("title-4")));
    }

    #[test]
    #[ignore = "needs a GTK display; run only on the test VM"]
    fn gtk_outside_click_clears_only_other_labels_and_theme_refresh_keeps_text() {
        gtk4::init().expect("GTK display");
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let first = rich_label("first `code`");
        let second = rich_label("second");
        column.append(&first);
        column.append(&second);
        first.select_region(0, 3);
        assert!(first.selection_bounds().is_some());
        clear_selection_except(column.upcast_ref(), Some(first.upcast_ref()));
        assert!(first.selection_bounds().is_some());
        assert!(second.selection_bounds().is_none());
        clear_selection_except(column.upcast_ref(), Some(second.upcast_ref()));
        assert!(first.selection_bounds().is_none());
        second.select_region(0, 3);
        assert!(second.selection_bounds().is_some());
        clear_selection_except(column.upcast_ref(), None);
        assert!(second.selection_bounds().is_none());
        refresh_theme();
        assert_eq!(first.text(), "first code");
        assert!(first.label().contains("foreground=\"#"));
    }

    #[test]
    #[ignore = "needs a GTK display; run alone"]
    fn gtk_command_card_copy_insert_run_save_share_details_row() {
        gtk4::init().expect("GTK display");
        let saved = std::rc::Rc::new(std::cell::Cell::new(0));
        let save_counted = saved.clone();
        const COMMAND: &str = "  printf '<b>ok</b>&'\n";
        let widget = command_card(
            &korterm_ai::CommandSuggestion {
                command: COMMAND.into(),
                purpose: "<b>inspect</b>".into(),
                risks: vec!["<i>risk</i>".into()],
            },
            "local · /tmp",
            move || save_counted.set(save_counted.get() + 1),
            Some(Box::new(|_| {})),
            Some(Box::new(|_| {})),
        );
        let frame = widget.downcast::<gtk4::Frame>().unwrap();
        let column = frame.child().unwrap().downcast::<gtk4::Box>().unwrap();
        assert!(frame.has_css_class("ai-command-card"));
        fn collect_labels(widget: &gtk4::Widget, labels: &mut Vec<String>) {
            if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
                if label.has_css_class("ai-command-code") {
                    assert_eq!(label.text(), COMMAND);
                } else {
                    assert!(!label.uses_markup());
                }
                labels.push(label.text().to_string());
            }
            if let Some(details) = widget.downcast_ref::<gtk4::Expander>() {
                assert!(!details.is_expanded());
                assert!(details.child().is_none());
                return;
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                collect_labels(&current, labels);
                child = current.next_sibling();
            }
        }
        let mut labels = Vec::new();
        collect_labels(column.upcast_ref(), &mut labels);
        assert!(labels.iter().any(|s| s == COMMAND));
        assert_eq!(labels.iter().filter(|s| *s == "local · /tmp").count(), 1);
        let header_row = column
            .first_child()
            .unwrap()
            .downcast::<gtk4::Box>()
            .unwrap();
        assert!(header_row.has_css_class("ai-command-header"));
        assert_eq!(
            header_row
                .first_child()
                .unwrap()
                .downcast::<gtk4::Label>()
                .unwrap()
                .text(),
            "local · /tmp"
        );
        assert!(header_row
            .last_child()
            .unwrap()
            .has_css_class("ai-quick-button"));
        assert!(labels.iter().any(|s| s.contains("<b>inspect</b>")));
        assert!(labels.iter().any(|s| s.contains("<i>risk</i>")));
        assert!(!labels
            .iter()
            .any(|s| s.contains(crate::i18n::text("not guarantees", "не гарантия"))));
        assert_eq!(saved.get(), 0);
        fn action(root: &gtk4::Widget, class: &str) -> Option<gtk4::Button> {
            if root.has_css_class(class) {
                return root.clone().downcast::<gtk4::Button>().ok();
            }
            let mut child = root.first_child();
            while let Some(widget) = child {
                if let Some(button) = action(&widget, class) {
                    return Some(button);
                }
                child = widget.next_sibling();
            }
            None
        }
        assert!(action(column.upcast_ref(), "ai-edit-button").is_none());
        let metadata_row = column.last_child().unwrap();
        assert!(metadata_row.has_css_class("ai-command-details"));
        assert!(!metadata_row.is_visible());
        let row = metadata_row.prev_sibling().unwrap();
        let details = row
            .first_child()
            .unwrap()
            .downcast::<gtk4::Expander>()
            .unwrap();
        details.set_expanded(true);
        assert!(metadata_row.is_visible());
        let actions = details.next_sibling().unwrap();
        let mut button = actions.first_child();
        for class in ["ai-copy-button", "ai-insert-button", "ai-run-button"] {
            let current = button.take().expect("three bottom actions");
            assert!(current.has_css_class(class));
            button = current.next_sibling();
        }
        assert!(button.is_none());
        let quick = action(column.upcast_ref(), "ai-quick-button").expect("save button");
        quick.emit_clicked();
        assert_eq!(saved.get(), 1);
        let copy = action(column.upcast_ref(), "ai-copy-button").expect("copy button");
        copy.emit_clicked();
        assert_eq!(saved.get(), 1);
        let clipboard = gtk4::gdk::Display::default().unwrap().clipboard();
        let copied = gtk4::glib::MainContext::default()
            .block_on(clipboard.read_text_future())
            .unwrap()
            .unwrap();
        assert_eq!(copied.as_str(), COMMAND);
    }

    #[test]
    fn inline_markup_uses_the_given_theme_and_defaults_to_the_terminal_palette() {
        let light = korterm_render::Theme::kornord_light();
        let color = |theme: &korterm_render::Theme| {
            format!(
                "foreground=\"#{:02x}{:02x}{:02x}\"",
                theme.foreground.r, theme.foreground.g, theme.foreground.b
            )
        };
        assert!(inline_markup_with_theme("`code`", &light).contains(&color(&light)));
        assert!(inline_markup("`code`").contains(&color(&crate::chrome_theme::terminal_theme())));
    }

    #[test]
    fn inline_markup_escapes_html_and_restricts_links() {
        let markup = inline_markup(
            "<b>x</b> **strong** *em* `a < b` [safe](https://example.com) [bad](file:///etc/passwd)",
        );
        assert!(markup.contains("&lt;b&gt;x&lt;/b&gt;"));
        assert!(markup.contains("<b>strong</b>"));
        assert!(markup.contains("<i>em</i>"));
        assert!(markup.contains("font_family=\"monospace\" foreground=\"#"));
        assert!(markup.contains(">a &lt; b</span>"));
        assert!(markup.contains("<a href=\"https://example.com\"><b><u>safe</u></b></a>"));
        assert!(!markup.contains("href=\"file:"));
    }

    #[test]
    fn needs_ltr_isolation_catches_ascii_bidi_overrides_and_wrap_strips_them() {
        let spoofed = "echo \u{202e}abc";
        assert!(needs_ltr_isolation(spoofed));
        assert!(!needs_ltr_isolation("echo abc"));
        assert!(!wrap_ltr_lines(spoofed).contains('\u{202e}'));
    }
}
