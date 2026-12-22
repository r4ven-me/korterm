//! Side panel with the SSH hosts, in the manner of Xshell's session manager: every host is a
//! card with its name and address, groups are coloured sections, and everything is managed from
//! here. The hosts come from `~/.ssh/config`, the groups from `hosts.yaml`; both are watched, so
//! a change made elsewhere shows at once.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib, pango};
use korterm_ssh::meta::{
    parse_color, Group, IdentityPassphrase, Meta, PasswordWhere, PANEL_WIDTH_MAX, PANEL_WIDTH_MIN,
};
use korterm_ssh::store::{self, Entry, Inventory, Paths};
use korterm_ssh::Host;

use crate::hosts_dialogs::{group_dialog, host_dialog, GroupForm, HostForm};
use crate::i18n::{is_russian, text};
use crate::passwords;
use crate::tabler_icons;
use crate::Ui;

/// The stripe colour of an ssh tab whose host has no group (Nord's frost).
const DEFAULT_ACCENT: &str = "#88c0d0";
/// Width the panel starts with, and the narrowest it can be dragged to.
pub const DEFAULT_WIDTH: i32 = 300;
const MIN_WIDTH: i32 = PANEL_WIDTH_MIN as i32;
/// Space between the list's scrollbar and the panel's edge, where the divider is.
const SCROLLBAR_GAP: i32 = 8;

#[derive(Clone, Debug, glib::Boxed)]
#[boxed_type(name = "KortermSshGroupDrag")]
struct GroupDrag(String);

/// How long a dragged width must stay as it is before it is saved.
const WIDTH_SAVE_DELAY: Duration = Duration::from_millis(500);
/// Changes of a file that come close together are one reload.
const RELOAD_DELAY: Duration = Duration::from_millis(250);

const STYLE: &str = r#"
/* The panel is Nord's second polar night, a step lighter than the terminal's #2e3440, so the
   two do not run together; cards are a step lighter again. */
.hosts-panel {
    background-color: #343b49;
    color: #d8dee9;
    /* A rounded floating panel like the tab strip and the command bar: the margin and the
       corners show the terminal's background (the paned behind it is painted in that colour). */
    margin: 4px 0 4px 6px;
    border-radius: 10px;
}
/* The handle between the panel and the terminal: a thin visible line, cut short top and bottom
   to where the corners of the panel begin to curve, and brighter under the pointer. GTK themes
   pad the handle (`.wide` is its other class), which made the gap wider than the rule below the
   same selector asks for; the padding is unset at a specificity above theirs. */
paned.terminal-column > separator.wide {
    background-color: transparent;
    background-image: linear-gradient(to right, transparent 1px, #4c566a 1px, #4c566a 3px, transparent 3px);
    border: none;
    box-shadow: none;
    padding: 0;
    min-width: 4px;
    margin: 14px 0;
}
/* Beside the open panel the bars keep 2 px on that side; with the 4 px handle that is the same
   6 px as at the window's right edge. The subordinate row keeps its 12 px inset relative to the
   main row on that side. */
paned.hosts-shown .session-strip {
    margin-left: 2px;
}
paned.hosts-shown .session-strip.lower-row {
    margin-left: 14px;
}
paned.hosts-shown .quick-bar {
    margin-left: 2px;
}
paned.terminal-column > separator.wide:hover {
    background-image: linear-gradient(to right, transparent 1px, #88c0d0 1px, #88c0d0 3px, transparent 3px);
}
.hosts-panel .hosts-top {
    padding: 8px 8px 4px 8px;
}
.hosts-panel entry {
    background-color: #2e3440;
    color: #eceff4;
    border: 1px solid #4c566a;
    border-radius: 8px;
    box-shadow: none;
}
.hosts-panel entry:focus-within {
    border-color: #88c0d0;
}
.hosts-panel entry image {
    color: #d8dee9;
    opacity: 0.7;
}
.hosts-panel .hosts-top button.flat {
    color: #d8dee9;
}
.hosts-panel .hosts-top button.flat:hover {
    background-color: alpha(#eceff4, 0.16);
}
/* The menu button's own button, not the flat class on the wrapper. */
.hosts-panel .hosts-top menubutton > button {
    background: transparent;
    color: #d8dee9;
    box-shadow: none;
}
.hosts-panel .hosts-top menubutton > button:hover {
    background-color: alpha(#eceff4, 0.16);
}
/* Context menus use an explicit Nord surface: popovers opened from the coloured panel must not
   inherit the dark label colour of a light group header. `contents` is not always a direct child
   when the popover has an arrow, so do not use a child combinator here. */
.korterm-context-menu contents {
    background-color: #3b4252;
    color: #eceff4;
}
.korterm-context-menu button.flat {
    background: transparent;
    color: #eceff4;
    box-shadow: none;
    text-shadow: none;
}
.korterm-context-menu button.flat label,
.korterm-context-menu button.flat image {
    color: #eceff4;
    opacity: 1;
}
.korterm-context-menu button.flat:hover {
    background-color: alpha(#eceff4, 0.16);
}
.korterm-context-menu button.flat:focus-visible {
    outline: 2px solid #88c0d0;
    outline-offset: -2px;
}
.korterm-context-menu button.flat:disabled label,
.korterm-context-menu button.flat:disabled image {
    opacity: 0.45;
}
.korterm-context-menu .menu-danger label,
.korterm-context-menu .menu-danger image {
    color: #fbfdf0;
}
.hosts-panel .host-section {
    margin-bottom: 4px;
}
/* The group a dragged host is over. */
.hosts-panel .host-section.drop {
    box-shadow: inset 0 0 0 2px #88c0d0;
    border-radius: 10px;
}
/* Where a host dropped directly on this card would land, next to it. */
.hosts-panel .host-card.drop-before {
    box-shadow: inset 0 2px 0 #88c0d0;
}
.hosts-panel .host-card.drop-after {
    box-shadow: inset 0 -2px 0 #88c0d0;
}
.hosts-panel .group-head {
    margin: 8px 8px 4px 8px;
    padding: 5px 10px;
    border-radius: 8px;
    background-color: #4c566a;
    color: #eceff4;
    font-weight: 700;
}
.hosts-panel .group-head.drop-before {
    box-shadow: inset 0 3px 0 #88c0d0;
}
.hosts-panel .group-head.drop-after {
    box-shadow: inset 0 -3px 0 #88c0d0;
}
.hosts-panel .group-head.plain {
    background-color: transparent;
    color: #d8dee9;
    opacity: 0.6;
    font-weight: 600;
    padding: 2px 10px;
}
.hosts-panel .group-head > .group-count {
    font-weight: 400;
    opacity: 1;
}
.hosts-panel .host-card {
    margin: 0 8px;
    padding: 6px 10px;
    border: 1px solid #4c566a;
    border-radius: 8px;
    background-color: #3b4252;
}
.hosts-panel .host-card.grouped {
    margin-left: 18px;
}
.hosts-panel .host-card:hover {
    background-color: #4c566a;
    border-color: #88c0d0;
}
.hosts-panel .host-card.selected {
    border-color: #88c0d0;
    background-color: #4c566a;
}
.hosts-panel .host-card:focus-visible {
    outline: 2px solid #88c0d0;
    outline-offset: -2px;
}
.hosts-panel .host-card.quick {
    border-style: dashed;
}
.hosts-panel .host-name {
    font-weight: 600;
    color: #fdfdfd;
}
.hosts-panel .host-key {
    color: #ebcb8b;
    opacity: 0.9;
}
.hosts-panel .host-addr {
    font-size: 0.85em;
    color: #fbfce0;
    opacity: 1;
    margin-top: 1px;
}
.hosts-panel .host-card.grouped:hover .host-addr,
.hosts-panel .host-card.grouped.selected .host-addr {
    color: #fdfdfd;
}
.hosts-panel .hosts-hint {
    color: #d8dee9;
    opacity: 0.6;
    margin: 16px 12px;
}
.hosts-panel .hosts-error {
    color: #bf616a;
    margin: 12px;
}
/* The panel keeps these built-in surfaces in both `interface-colors` modes: this module is
   recoloured from the terminal scheme, not from the desktop GTK theme. */
.hosts-panel { background-color: #3b4252; }
.hosts-panel .group-head.plain { background-color: transparent; opacity: 1; }
.hosts-panel .host-card:not(.grouped) { background-color: #434c5e; color: #fdfdfd; }
.hosts-panel .host-card:not(.grouped):hover { background-color: #556076; border-color: #88c0d0; color: #fdfdfd; }
.hosts-panel .host-card:not(.grouped).selected { background-color: #556076; color: #fbfdff; }
.hosts-panel .hosts-hint { color: #fbfce0; opacity: 1; }
.hosts-panel .hosts-error { color: #fbfcdf; }
.hosts-panel .host-card:not(.grouped) .host-addr,
.hosts-panel .host-card:not(.grouped) .host-name { color: inherit; opacity: 1; }
"#;

fn install_style() {
    crate::chrome_theme::register_terminal(STYLE);
}

/// The one colour group titles are written in: Nord's darkest. The background is fitted to it,
/// not the other way round, so every title looks the same whatever the group's colour.
const TITLE_INK: &str = "#2e3440";

/// Relative luminance of an sRGB colour, as WCAG defines it.
fn luminance([r, g, b]: [u8; 3]) -> f64 {
    let linear = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// WCAG contrast ratio of two relative luminances (1 to 21).
fn contrast(a: f64, b: f64) -> f64 {
    let (light, dark) = if a > b { (a, b) } else { (b, a) };
    (light + 0.05) / (dark + 0.05)
}

/// The background of a group's header: the group's colour, made lighter (mixed with white a
/// sixth of the way at a time) until `TITLE_INK` reads on it at a ratio of 4.5. A colour that
/// already reads is left as it is.
fn header_background(color: [u8; 3]) -> [u8; 3] {
    let ink = luminance(parse_color(TITLE_INK).unwrap_or([0; 3]));
    let mut background = color;
    for _ in 0..16 {
        if contrast(luminance(background), ink) >= 4.5 {
            break;
        }
        background = background.map(|c| c + (255 - c).div_ceil(6));
    }
    background
}

/// The CSS that gives each group its colour, by the `grp-N` class of the group's position.
///
/// The title's `color` is set on the label itself, not only on the `.group-head` box it sits in:
/// the system theme's `label:backdrop` rule (for a window that is not focused) matches the label
/// directly, and a rule that matches an element always wins over one a child would otherwise
/// inherit from its parent, whatever the two rules' priority. Left to inherit, a group's title and
/// count would turn that rule's one grey on every colour as soon as the window lost focus,
/// unreadable on some. `label:backdrop` needs repeating in our own CSS for the same reason.
fn colors_css(meta: &Meta) -> String {
    let mut css = String::new();
    for (i, group) in meta.groups.iter().enumerate() {
        let [r, g, b] = parse_color(&meta.color_of(&group.name)).unwrap_or([136, 192, 208]);
        let [hr, hg, hb] = header_background([r, g, b]);
        css.push_str(&format!(
            ".hosts-panel .host-card.grp-{i} {{ background-image: linear-gradient(rgba({r}, {g}, {b}, 0.22), rgba({r}, {g}, {b}, 0.22)); border-color: rgba({r}, {g}, {b}, 0.70); }}\n\
             .hosts-panel .host-card.grp-{i}:hover {{ background-image: linear-gradient(rgba({r}, {g}, {b}, 0.36), rgba({r}, {g}, {b}, 0.36)); border-color: rgb({r}, {g}, {b}); box-shadow: inset 0 0 0 1px rgba({r}, {g}, {b}, 0.55); }}\n\
             .hosts-panel .host-card.grp-{i}.selected {{ background-image: linear-gradient(rgba({r}, {g}, {b}, 0.48), rgba({r}, {g}, {b}, 0.48)); border-color: rgb({r}, {g}, {b}); box-shadow: inset 0 0 0 1px rgb({r}, {g}, {b}); }}\n\
             .hosts-panel .group-head.grp-{i} {{ background-color: rgb({hr}, {hg}, {hb}); }}\n\
             .hosts-panel .group-head.grp-{i}:hover {{ box-shadow: inset 0 0 0 2px rgba(46, 52, 64, 0.38); }}\n\
             .hosts-panel .group-head.grp-{i} > .group-title,\n\
             .hosts-panel .group-head.grp-{i} > .group-count,\n\
             .hosts-panel .group-head.grp-{i} > .group-chevron,\n\
             .hosts-panel .group-head.grp-{i} > .group-icon {{ color: {TITLE_INK}; }}\n"
        ));
    }
    css
}

/// One block of the list: a group (with its position in `Meta`) or the hosts without one.
struct Section<'a> {
    group: Option<(usize, &'a Group)>,
    entries: Vec<&'a Entry>,
}

fn matches(entry: &Entry, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let host = &entry.host;
    [
        Some(host.name.as_str()),
        Some(host.host.as_str()),
        host.user.as_deref(),
        host.group.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|text| text.to_lowercase().contains(query))
        || host.port.is_some_and(|p| p.to_string() == query)
}

/// What the panel shows for `query` (lower case): groups in their order, then the hosts
/// without a group. While searching, groups with no match are left out.
fn layout<'a>(inventory: &'a Inventory, query: &str) -> Vec<Section<'a>> {
    let mut sections = Vec::new();
    for (i, group) in inventory.meta.groups.iter().enumerate() {
        let entries: Vec<&Entry> = inventory
            .entries
            .iter()
            .filter(|e| e.host.group.as_deref() == Some(group.name.as_str()) && matches(e, query))
            .collect();
        if query.is_empty() || !entries.is_empty() {
            sections.push(Section {
                group: Some((i, group)),
                entries,
            });
        }
    }
    let loose: Vec<&Entry> = inventory
        .entries
        .iter()
        .filter(|e| {
            e.host
                .group
                .as_deref()
                .is_none_or(|g| inventory.meta.group(g).is_none())
        })
        .filter(|e| matches(e, query))
        .collect();
    if !loose.is_empty() {
        sections.push(Section {
            group: None,
            entries: loose,
        });
    }
    sections
}

fn visible_entries<'a>(inventory: &'a Inventory, query: &str) -> Vec<&'a Entry> {
    layout(inventory, query)
        .into_iter()
        .filter(|section| {
            !section
                .group
                .is_some_and(|(_, g)| g.collapsed && query.is_empty())
        })
        .flat_map(|section| section.entries)
        .collect()
}

fn selection_index(current: Option<usize>, length: usize, direction: i32) -> Option<usize> {
    if length == 0 {
        return None;
    }
    Some(match current {
        Some(index) if direction < 0 => index.min(length - 1).saturating_sub(1),
        Some(index) => index.saturating_add(1).min(length - 1),
        None if direction < 0 => length - 1,
        None => 0,
    })
}

fn quick_target(inventory: &Inventory, raw: &str, selected: Option<&str>) -> Option<Host> {
    let visible = visible_entries(inventory, &raw.trim().to_lowercase());
    visible
        .iter()
        .find(|entry| Some(entry.host.name.as_str()) == selected)
        .or_else(|| visible.first())
        .map(|entry| entry.host.clone())
        .or_else(|| Host::from_target(raw.trim()))
}

// No payloads or names: this trace is safe to enable with a real inventory.
thread_local! {
    static INTERACTION_TOKEN: Cell<u64> = const { Cell::new(0) };
}

fn trace(token: u64, event: &str) {
    let token = if token == 0 {
        INTERACTION_TOKEN.with(Cell::get)
    } else {
        token
    };
    if std::env::var_os("KORTERM_TRACE_HOSTS_DND").is_some() {
        eprintln!(
            "hosts-dnd time={} token={token} {event}",
            glib::monotonic_time()
        );
    }
}

#[derive(Default)]
struct HeaderSequence {
    token: u64,
    pressed: bool,
    dragged: bool,
    origin: (f64, f64),
}

impl HeaderSequence {
    fn press(&mut self) {
        self.token = glib::monotonic_time() as u64;
        INTERACTION_TOKEN.with(|token| token.set(self.token));
        self.pressed = true;
        self.dragged = false;
        trace(self.token, "group press");
    }

    fn release(&mut self) -> bool {
        let activate = self.pressed && !self.dragged;
        self.pressed = false;
        trace(self.token, "group release");
        activate
    }
}

struct State {
    paths: Option<Paths>,
    inventory: Inventory,
    error: Option<String>,
    selected: Option<String>,
}

struct Inner {
    widget: gtk4::Box,
    search: gtk4::SearchEntry,
    scroll: gtk4::ScrolledWindow,
    list: gtk4::Box,
    /// Gives the groups their colours; reloaded with the groups.
    colors: gtk4::CssProvider,
    state: RefCell<State>,
    /// The cards on show, by host name.
    cards: RefCell<Vec<(String, gtk4::Box)>>,
    /// The trimmed search text used by the cards; direct-target usernames are case-sensitive.
    rendered_query: RefCell<String>,
    selection_scroll_tick: RefCell<Option<gtk4::TickCallbackId>>,
    /// Invalidates scroll restoration when another rebuild or selection takes precedence.
    scroll_revision: Cell<u64>,
    ui: RefCell<Weak<Ui>>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
    reload_pending: Cell<bool>,
    dragging: Cell<bool>,
    deferred_reload: Cell<bool>,
    deferred_rebuild: Cell<bool>,
    /// The handle between the panel and the terminal.
    paned: RefCell<Option<glib::WeakRef<gtk4::Paned>>>,
    /// Whether the saved width has been applied (once, when the file is first read).
    width_applied: Cell<bool>,
    /// Set while the code, not the user, moves the handle.
    width_applying: Cell<bool>,
    width_save_pending: Cell<Option<u32>>,
    width_before_hide: Cell<Option<i32>>,
}

#[derive(Clone)]
pub struct HostsPanel {
    pub widget: gtk4::Box,
    inner: Rc<Inner>,
}

/// A handler that does nothing once the panel is gone.
fn bind(inner: &Rc<Inner>, f: impl Fn(&Rc<Inner>) + 'static) -> Rc<dyn Fn()> {
    let weak = Rc::downgrade(inner);
    Rc::new(move || {
        if let Some(inner) = weak.upgrade() {
            f(&inner);
        }
    })
}

fn flat_button(icon: &str, tooltip: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.add_css_class("flat");
    let image = gtk4::Image::from_icon_name(icon);
    tabler_icons::apply_role(&image, tabler_icons::Role::Toolbar);
    button.set_child(Some(&image));
    crate::chrome::set_tooltip(&button, tooltip);
    button
}

pub(crate) enum MenuItem {
    Action {
        label: String,
        icon: &'static str,
        run: Rc<dyn Fn()>,
        danger: bool,
    },
    Separator,
}

pub(crate) fn item(label: &str, icon: &'static str, run: Rc<dyn Fn()>) -> MenuItem {
    MenuItem::Action {
        label: label.to_string(),
        icon,
        run,
        danger: false,
    }
}

pub(crate) fn danger(label: &str, icon: &'static str, run: Rc<dyn Fn()>) -> MenuItem {
    MenuItem::Action {
        label: label.to_string(),
        icon,
        run,
        danger: true,
    }
}

/// "Move" items for an element at `position` (`None`: not found, so neither shows) among
/// `count` in all, each left out rather than shown and disabled where there is nowhere to move
/// it to. Shared by this panel's own group menu and the quick commands plugin's.
pub(crate) fn move_items(
    position: Option<usize>,
    count: usize,
    labels: (&str, &str),
    icons: (&'static str, &'static str),
    earlier: Rc<dyn Fn()>,
    later: Rc<dyn Fn()>,
) -> Vec<MenuItem> {
    let mut items = Vec::new();
    if position.is_some_and(|p| p > 0) {
        items.push(item(labels.0, icons.0, earlier));
    }
    if position.is_some_and(|p| p + 1 < count) {
        items.push(item(labels.1, icons.1, later));
    }
    items
}

/// Fills a popover with a button for each action, an icon and a label each, as the terminal's
/// context menu does.
pub(crate) fn fill_menu(popover: &gtk4::Popover, items: Vec<MenuItem>) {
    popover.add_css_class("korterm-context-menu");
    popover.connect_map(|popover| {
        trace(
            0,
            &format!(
                "popover map visible={} mapped={}",
                popover.is_visible(),
                popover.is_mapped()
            ),
        )
    });
    popover.connect_unmap(|_| trace(0, "popover unmap"));
    popover.connect_closed(|_| trace(0, "popover closed"));
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.set_margin_top(4);
    column.set_margin_bottom(4);
    column.set_margin_start(4);
    column.set_margin_end(4);
    for entry in items {
        match entry {
            MenuItem::Separator => {
                let line = gtk4::Separator::new(gtk4::Orientation::Horizontal);
                line.set_margin_top(4);
                line.set_margin_bottom(4);
                column.append(&line);
            }
            MenuItem::Action {
                label,
                icon,
                run,
                danger,
            } => {
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let image = gtk4::Image::from_icon_name(icon);
                tabler_icons::apply_role(&image, tabler_icons::Role::Action);
                row.append(&image);
                let text = gtk4::Label::new(Some(&label));
                text.set_xalign(0.0);
                row.append(&text);
                let button = gtk4::Button::new();
                button.add_css_class("flat");
                if danger {
                    button.add_css_class("menu-danger");
                }
                button.set_child(Some(&row));
                // Weak: the popover owns this button, and the button's handler must not own it back.
                let popover = popover.downgrade();
                button.connect_clicked(move |_| {
                    if let Some(popover) = popover.upgrade() {
                        popover.popdown();
                    }
                    trace(0, "menu clicked");
                    run();
                });
                column.append(&button);
            }
        }
    }
    popover.set_child(Some(&column));
}

/// A menu that opens at a point of `parent`, for a right click.
pub(crate) fn popup_menu(parent: &impl IsA<gtk4::Widget>, x: f64, y: f64, items: Vec<MenuItem>) {
    popup_menu_then(parent, x, y, items, || {});
}

/// Like `popup_menu`; `closed` runs once the menu has closed, by an action or a click elsewhere.
pub(crate) fn popup_menu_then(
    parent: &impl IsA<gtk4::Widget>,
    x: f64,
    y: f64,
    items: Vec<MenuItem>,
    closed: impl Fn() + 'static,
) {
    let popover = gtk4::Popover::new();
    popover.set_autohide(true);
    popover.set_parent(parent);
    popover.set_has_arrow(false);
    popover.set_halign(gtk4::Align::Start);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    fill_menu(&popover, items);
    // A popover is a child of its parent until it is unparented; do it once it has closed.
    popover.connect_closed(move |popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || {
            if popover.parent().is_some() {
                popover.unparent();
            }
        });
        // After the action of the menu has run, so that it can close what it needs first.
        closed();
    });
    popover.popup();
}

impl HostsPanel {
    /// The panel starts hidden and empty; `attach` fills it.
    pub fn new() -> Self {
        install_style();
        let widget = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        widget.set_width_request(MIN_WIDTH);
        // Its width is the paned's to decide; an expanding child would claim half the window.
        widget.set_hexpand(false);
        widget.set_visible(false);
        widget.add_css_class("hosts-panel");
        widget.set_overflow(gtk4::Overflow::Hidden);

        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        top.add_css_class("hosts-top");
        let search = gtk4::SearchEntry::new();
        search.set_placeholder_text(Some(text(
            "Search, or type user@host",
            "Поиск или адрес вида пользователь@узел",
        )));
        search.set_hexpand(true);
        let add = flat_button(
            "korterm-tabler-plus-symbolic",
            text("New host", "Новый узел"),
        );
        let more = gtk4::MenuButton::new();
        let more_icon = gtk4::Image::from_icon_name("korterm-tabler-dots-vertical-symbolic");
        tabler_icons::apply_role(&more_icon, tabler_icons::Role::Toolbar);
        more.set_child(Some(&more_icon));
        crate::chrome::set_tooltip(&more, text("More", "Ещё"));
        more.add_css_class("flat");
        top.append(&search);
        top.append(&add);
        top.append(&more);
        widget.append(&top);

        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_vexpand(true);
        scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroll.set_child(Some(&list));
        // A gap on the right: the scrollbar sits here, apart from the divider that resizes the
        // panel, so the two can each be grabbed.
        scroll.set_margin_end(SCROLLBAR_GAP);
        // A hand over the scrollbar, and for the whole drag: the cursor of the widget under the
        // grab stays.
        scroll.vscrollbar().set_cursor_from_name(Some("pointer"));
        widget.append(&scroll);
        widget.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));

        let colors = gtk4::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &colors,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }

        let inner = Rc::new(Inner {
            widget: widget.clone(),
            search: search.clone(),
            scroll,
            list,
            colors,
            state: RefCell::new(State {
                paths: None,
                inventory: Inventory::default(),
                error: None,
                selected: None,
            }),
            cards: RefCell::new(Vec::new()),
            rendered_query: RefCell::new(String::new()),
            selection_scroll_tick: RefCell::new(None),
            scroll_revision: Cell::new(0),
            ui: RefCell::new(Weak::new()),
            monitors: RefCell::new(Vec::new()),
            reload_pending: Cell::new(false),
            dragging: Cell::new(false),
            deferred_reload: Cell::new(false),
            deferred_rebuild: Cell::new(false),
            paned: RefCell::new(None),
            width_applied: Cell::new(false),
            width_applying: Cell::new(false),
            width_save_pending: Cell::new(None),
            width_before_hide: Cell::new(None),
        });

        install_autoscroll(&inner);
        {
            let weak = Rc::downgrade(&inner);
            widget.connect_unmap(move |_| {
                if let Some(inner) = weak.upgrade() {
                    clear_markers(inner.list.upcast_ref());
                    cancel_selection_scroll(&inner);
                    inner
                        .scroll_revision
                        .set(inner.scroll_revision.get().wrapping_add(1));
                }
            });
        }
        {
            let run = bind(&inner, flush_search);
            search.connect_search_changed(move |_| run());
        }
        {
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = Rc::downgrade(&inner);
            keys.connect_key_pressed(move |_, key, _, modifiers| {
                let Some(direction) = arrow_direction(key, modifiers) else {
                    return glib::Propagation::Proceed;
                };
                if let Some(inner) = weak.upgrade() {
                    move_selection(&inner, direction, false);
                }
                glib::Propagation::Stop
            });
            search.add_controller(keys);
        }
        {
            let run = bind(&inner, quick_connect);
            search.connect_activate(move |_| run());
        }
        {
            let run = bind(&inner, |inner| new_host(inner, None));
            add.connect_clicked(move |_| run());
        }
        let menu = gtk4::Popover::new();
        fill_menu(
            &menu,
            vec![
                item(
                    text("New host…", "Новый узел…"),
                    "korterm-tabler-plus-symbolic",
                    bind(&inner, |inner| new_host(inner, None)),
                ),
                item(
                    text("New group…", "Новая группа…"),
                    "korterm-tabler-folder-plus-symbolic",
                    bind(&inner, new_group),
                ),
                MenuItem::Separator,
                item(
                    text("Collapse all groups", "Свернуть все группы"),
                    "korterm-tabler-chevron-right-symbolic",
                    bind(&inner, |inner| set_all_collapsed(inner, true)),
                ),
                item(
                    text("Expand all groups", "Развернуть все группы"),
                    "korterm-tabler-chevron-down-symbolic",
                    bind(&inner, |inner| set_all_collapsed(inner, false)),
                ),
                MenuItem::Separator,
                item(
                    text("Reload", "Обновить"),
                    "korterm-tabler-refresh-symbolic",
                    bind(&inner, reload),
                ),
            ],
        );
        more.set_popover(Some(&menu));

        Self { widget, inner }
    }

    /// Connects the panel to its window and starts reading the host files.
    pub fn attach(&self, ui: Weak<Ui>, paned: &gtk4::Paned) {
        *self.inner.ui.borrow_mut() = ui;
        let inner = &self.inner;
        *inner.paned.borrow_mut() = Some(paned.downgrade());
        {
            let weak = Rc::downgrade(inner);
            paned.connect_position_notify(move |_| {
                if let Some(inner) = weak.upgrade() {
                    if !inner.width_applying.get() {
                        schedule_width_save(&inner);
                    }
                }
            });
        }
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        match (crate::settings::config_dir(), home) {
            (Some(dir), Some(home)) => {
                let paths = Paths::new(&dir, &home);
                watch(inner, &paths.ssh_config);
                watch(inner, &paths.meta);
                inner.state.borrow_mut().paths = Some(paths);
                let weak = Rc::downgrade(inner);
                glib::idle_add_local_once(move || {
                    if let Some(inner) = weak.upgrade() {
                        reload(&inner);
                    }
                });
            }
            _ => {
                inner.state.borrow_mut().error = Some(
                    text(
                        "There is no configuration directory or home directory.",
                        "Не найдены каталог конфигурации или домашний каталог.",
                    )
                    .into(),
                );
                rebuild(inner);
            }
        }
    }

    pub(crate) fn flush_geometry(&self) {
        save_pending_width(&self.inner);
    }

    pub fn hide(&self) {
        if self.widget.is_mapped() {
            self.inner
                .width_before_hide
                .set(paned(&self.inner).map(|p| p.position()).filter(|&w| w > 0));
        }
        self.widget.set_visible(false);
    }

    pub fn toggle(&self) {
        if self.widget.get_visible() {
            self.hide();
        } else {
            if let (Some(paned), Some(width)) =
                (paned(&self.inner), self.inner.width_before_hide.get())
            {
                paned.set_position(width);
            }
            self.widget.set_visible(true);
            self.inner.search.grab_focus();
            // Asked here, not at start-up: the window is on screen by now.
            if let Some(paths) = paths(&self.inner) {
                offer_migration(&self.inner, &paths);
            }
        }
    }
}

/// Reloads when `path` changes, whoever changed it. A symlink is watched at its target as
/// well, since that is where an edit lands.
fn watch(inner: &Rc<Inner>, path: &Path) {
    watch_one(inner, path);
    if let Ok(real) = std::fs::canonicalize(path) {
        if real != path {
            watch_one(inner, &real);
        }
    }
}

fn watch_one(inner: &Rc<Inner>, path: &Path) {
    let file = gio::File::for_path(path);
    match file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
        Ok(monitor) => {
            let weak = Rc::downgrade(inner);
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(inner) = weak.upgrade() {
                    schedule_reload(&inner);
                }
            });
            inner.monitors.borrow_mut().push(monitor);
        }
        Err(err) => eprintln!("korterm: cannot watch {}: {err}", path.display()),
    }
}

fn schedule_reload(inner: &Rc<Inner>) {
    if inner.reload_pending.replace(true) {
        return;
    }
    let weak = Rc::downgrade(inner);
    glib::timeout_add_local_once(RELOAD_DELAY, move || {
        if let Some(inner) = weak.upgrade() {
            inner.reload_pending.set(false);
            reload(&inner);
        }
    });
}

fn paned(inner: &Rc<Inner>) -> Option<gtk4::Paned> {
    inner
        .paned
        .borrow()
        .as_ref()
        .and_then(|weak| weak.upgrade())
}

/// Puts the handle where the user left it last time. Done once; after that the user's own
/// dragging is the only thing that moves it.
fn apply_width(inner: &Rc<Inner>, width: Option<u32>) {
    if inner.width_applied.replace(true) {
        return;
    }
    if let (Some(paned), Some(width)) = (paned(inner), width) {
        inner.width_applying.set(true);
        paned.set_position(width as i32);
        inner.width_applying.set(false);
    }
}

/// Saves the panel's width once the user has stopped dragging.
fn schedule_width_save(inner: &Rc<Inner>) {
    if !inner.widget.is_mapped() {
        return;
    }
    let Some(paned) = paned(inner).filter(|p| p.position() > 0) else {
        return;
    };
    let width = paned.position().clamp(MIN_WIDTH, PANEL_WIDTH_MAX as i32) as u32;
    if inner.width_save_pending.replace(Some(width)).is_some() {
        return;
    }
    let weak = Rc::downgrade(inner);
    glib::timeout_add_local_once(WIDTH_SAVE_DELAY, move || {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        save_pending_width(&inner);
    });
}

fn save_pending_width(inner: &Rc<Inner>) {
    let (Some(width), Some(paths)) = (inner.width_save_pending.take(), paths(inner)) else {
        return;
    };
    let saved = store::update_meta(&paths, |meta| {
        meta.panel_width = Some(width);
        Ok(())
    });
    if let Err(err) = saved {
        eprintln!("korterm: cannot save the panel width: {err}");
    }
}

fn paths(inner: &Rc<Inner>) -> Option<Paths> {
    inner.state.borrow().paths.clone()
}

fn ui(inner: &Rc<Inner>) -> Option<Rc<Ui>> {
    inner.ui.borrow().upgrade()
}

fn inventory(inner: &Rc<Inner>) -> Inventory {
    inner.state.borrow().inventory.clone()
}

fn reload(inner: &Rc<Inner>) {
    trace(0, "reload request");
    if inner.dragging.get() {
        inner.deferred_reload.set(true);
        return;
    }
    trace(0, "reload execute");
    let Some(paths) = paths(inner) else {
        return;
    };
    let loaded = Inventory::load(&paths);
    let width = loaded.as_ref().ok().and_then(|inv| inv.meta.panel_width);
    {
        let mut state = inner.state.borrow_mut();
        match loaded {
            Ok(inventory) => {
                state.inventory = inventory;
                state.error = None;
            }
            Err(err) => {
                state.error = Some(format!(
                    "{}: {err}",
                    text("The hosts could not be loaded", "Не удалось загрузить узлы")
                ))
            }
        }
    }
    trace(0, "reload model-complete");
    apply_width(inner, width);
    rebuild(inner);
}

thread_local! {
    /// Only the first window asks about an old `hosts.yaml`.
    static MIGRATION_OFFERED: Cell<bool> = const { Cell::new(false) };
}

/// Names for a message: the first few, then how many more.
fn name_list<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.into_iter().collect();
    let mut text = names.iter().take(6).copied().collect::<Vec<_>>().join(", ");
    if names.len() > 6 {
        text.push_str(&if is_russian() {
            format!(" и ещё {}", names.len() - 6)
        } else {
            format!(" and {} more", names.len() - 6)
        });
    }
    text
}

/// A `hosts.yaml` of the first version holds whole hosts. What the SSH config lacks is added to it
/// only after the user agrees; until then the file is left alone.
fn offer_migration(inner: &Rc<Inner>, paths: &Paths) {
    if MIGRATION_OFFERED.with(|offered| offered.replace(true)) {
        return;
    }
    let plan = match store::pending_migration(paths) {
        Ok(Some(plan)) => plan,
        Ok(None) => return,
        Err(err) => {
            eprintln!("korterm: cannot read hosts.yaml: {err}");
            return;
        }
    };
    if plan.add.is_empty() && plan.skipped.is_empty() {
        // Only the layout of hosts.yaml changes; nothing is added to the SSH config.
        if let Err(err) = store::apply_migration(paths) {
            eprintln!("korterm: cannot convert hosts.yaml: {err}");
        }
        return;
    }
    let Some(ui) = ui(inner) else {
        return;
    };
    let mut detail = String::from(text(
        "The old hosts.yaml lists hosts that ~/.ssh/config does not have yet",
        "В старом hosts.yaml перечислены узлы, которых ещё нет в ~/.ssh/config",
    ));
    if !plan.add.is_empty() {
        detail.push_str(&if is_russian() {
            format!(
                ": {}. Они будут добавлены туда как блоки Host",
                name_list(plan.add.iter().map(|h| h.name.as_str()))
            )
        } else {
            format!(
                ": {}. They are added to it as Host blocks",
                name_list(plan.add.iter().map(|h| h.name.as_str()))
            )
        });
    }
    detail.push('.');
    if !plan.skipped.is_empty() {
        detail.push_str(&if is_russian() {
            format!(
                " Не добавлены, потому что их имена нельзя использовать в строке Host: {}.",
                name_list(plan.skipped.iter().map(String::as_str))
            )
        } else {
            format!(
                " Not added, because their names do not fit on a Host line: {}.",
                name_list(plan.skipped.iter().map(String::as_str))
            )
        });
    }
    detail.push_str(text(
        " The old file is kept as hosts.yaml.bak. Until you agree, hosts.yaml is left as it is.",
        " Старый файл будет сохранён как hosts.yaml.bak. До вашего согласия hosts.yaml останется \
         без изменений.",
    ));
    let paths = paths.clone();
    let weak = Rc::downgrade(inner);
    ui.ask(
        text(
            "Move hosts to ~/.ssh/config?",
            "Перенести узлы в ~/.ssh/config?",
        ),
        &detail,
        text("Add to ~/.ssh/config", "Добавить в ~/.ssh/config"),
        Rc::new(move |_ui: &Ui| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            match store::apply_migration(&paths) {
                Ok(_) => reload(&inner),
                Err(err) => report(
                    &inner,
                    text("The hosts were not moved", "Не удалось перенести узлы"),
                    &err.to_string(),
                ),
            }
        }),
    );
}

fn flush_search(inner: &Rc<Inner>) {
    let query = inner.search.text().trim().to_string();
    if *inner.rendered_query.borrow() != query {
        rebuild(inner);
    }
}

fn rebuild(inner: &Rc<Inner>) {
    trace(0, "rebuild request");
    if inner.dragging.get() {
        inner.deferred_rebuild.set(true);
        return;
    }
    trace(0, "rebuild execute");
    cancel_selection_scroll(inner);
    let revision = inner.scroll_revision.get().wrapping_add(1);
    inner.scroll_revision.set(revision);
    let raw = inner.search.text().trim().to_string();
    let query = raw.to_lowercase();
    *inner.rendered_query.borrow_mut() = raw.clone();
    let scrolled = inner.scroll.vadjustment().value();
    while let Some(child) = inner.list.first_child() {
        inner.list.remove(&child);
    }
    inner.cards.borrow_mut().clear();

    let (inventory, error, selected) = {
        let state = inner.state.borrow();
        (
            state.inventory.clone(),
            state.error.clone(),
            state.selected.clone(),
        )
    };
    inner.colors.load_from_data(&colors_css(&inventory.meta));
    // Filtering and collapsed groups must not leave an invisible host selected.
    let visible = visible_entries(&inventory, &query);
    let selected = selected.filter(|name| visible.iter().any(|entry| entry.host.name == *name));
    inner.state.borrow_mut().selected = selected.clone();

    if let Some(error) = error {
        let label = gtk4::Label::new(Some(&error));
        label.add_css_class("hosts-error");
        label.set_wrap(true);
        label.set_xalign(0.0);
        label.set_selectable(true);
        inner.list.append(&label);
        return;
    }

    if !inventory.notes.is_empty() {
        let notes = format!(
            "{}:\n{}",
            text("SSH configuration notes", "Замечания к конфигурации SSH"),
            inventory.notes.join("\n")
        );
        let label = gtk4::Label::new(Some(&notes));
        label.add_css_class("hosts-error");
        label.set_wrap(true);
        label.set_xalign(0.0);
        label.set_selectable(true);
        inner.list.append(&label);
    }

    let sections = layout(&inventory, &query);
    let any_group = !inventory.meta.groups.is_empty();
    let shown: usize = sections.iter().map(|s| s.entries.len()).sum();

    for section in &sections {
        let block = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        block.add_css_class("host-section");
        let collapsed = section
            .group
            .is_some_and(|(_, g)| g.collapsed && query.is_empty());
        match section.group {
            Some((index, group)) => block.append(&group_header(
                inner,
                index,
                &group.name,
                group.icon.as_deref(),
                section.entries.len(),
                collapsed,
            )),
            // Hosts without a group get a heading only when there are groups to tell them from.
            None if any_group => block.append(&plain_header(text("Ungrouped", "Без группы"))),
            None => {}
        }
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        body.set_visible(!collapsed);
        for entry in section.entries.iter().filter(|_| !collapsed) {
            let index = section.group.map(|(i, _)| i);
            let is_selected = selected.as_deref() == Some(entry.host.name.as_str());
            body.append(&card(inner, entry, index, is_selected));
        }
        block.append(&body);
        accept_hosts(inner, &block, section.group.map(|(_, g)| g.name.clone()));
        inner.list.append(&block);
    }

    if shown == 0 {
        if inventory.entries.is_empty() && query.is_empty() {
            inner.list.append(&hint(text(
                "No hosts yet.\nPress + to add one, or put Host blocks in ~/.ssh/config.",
                "Узлов пока нет.\nНажмите +, чтобы добавить узел, или добавьте блоки Host в \
                 ~/.ssh/config.",
            )));
        } else if let Some(host) = Host::from_target(&raw) {
            inner.list.append(&quick_card(inner, host));
        } else {
            inner
                .list
                .append(&hint(text("Nothing found.", "Ничего не найдено.")));
        }
    }

    // The new list is shorter or longer than the old one; keep the place in it.
    let weak = Rc::downgrade(inner);
    glib::idle_add_local_once(move || {
        if let Some(inner) = weak.upgrade() {
            if inner.scroll_revision.get() == revision {
                inner.scroll.vadjustment().set_value(scrolled);
            }
        }
    });
}

/// Lets a dragged host be dropped on `block`, which moves it to `group` (none: out of its group).
fn accept_hosts(inner: &Rc<Inner>, block: &gtk4::Box, group: Option<String>) {
    let drop = gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
    trace_target(&drop, "host");
    {
        let weak = Rc::downgrade(inner);
        drop.connect_drop(move |_, value, _, _| {
            let (Some(inner), Ok(name)) = (weak.upgrade(), value.get::<String>()) else {
                return false;
            };
            // Not inside the drop handler: the move rebuilds the list the drag came from.
            let group = group.clone();
            glib::idle_add_local_once(move || move_to_group(&inner, &name, group.as_deref()));
            true
        });
    }
    {
        let target = block.downgrade();
        drop.connect_enter(move |_, _, _| {
            if let Some(block) = target.upgrade() {
                block.add_css_class("drop");
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let target = block.downgrade();
        drop.connect_leave(move |_| {
            if let Some(block) = target.upgrade() {
                block.remove_css_class("drop");
            }
        });
    }
    block.add_controller(drop);
}

/// Highlights `widget` (a host card) with `drop-before`/`drop-after` while a drag crosses its
/// top or bottom half, and calls `on_drop(dragged_name, after)` when a host is dropped there:
/// `after` is true for the bottom half. Lets a card be a precise reorder target, on top of
/// `accept_hosts`'s coarser "drop anywhere in this group" target on the group's whole box.
fn accept_reorder(widget: &gtk4::Box, on_drop: impl Fn(String, bool) + 'static) {
    fn mark_half(widget: &gtk4::Box, y: f64) -> bool {
        let after = y >= f64::from(widget.height().max(1)) / 2.0;
        widget.remove_css_class(if after { "drop-before" } else { "drop-after" });
        widget.add_css_class(if after { "drop-after" } else { "drop-before" });
        after
    }
    let drop = gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
    trace_target(&drop, "host");
    {
        let target = widget.downgrade();
        drop.connect_motion(move |_, _, y| {
            if let Some(widget) = target.upgrade() {
                mark_half(&widget, y);
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let target = widget.downgrade();
        drop.connect_leave(move |_| {
            if let Some(widget) = target.upgrade() {
                widget.remove_css_class("drop-before");
                widget.remove_css_class("drop-after");
            }
        });
    }
    {
        let target = widget.downgrade();
        drop.connect_drop(move |_, value, _, y| {
            let Some(widget) = target.upgrade() else {
                return false;
            };
            let after = mark_half(&widget, y);
            widget.remove_css_class("drop-before");
            widget.remove_css_class("drop-after");
            let Ok(name) = value.get::<String>() else {
                return false;
            };
            on_drop(name, after);
            true
        });
    }
    widget.add_controller(drop);
}

fn hint(text: &str) -> gtk4::Label {
    let label = gtk4::Label::new(Some(text));
    label.add_css_class("hosts-hint");
    label.set_wrap(true);
    label.set_xalign(0.0);
    label
}

fn plain_header(text: &str) -> gtk4::Label {
    let label = gtk4::Label::new(Some(text));
    label.add_css_class("group-head");
    label.add_css_class("plain");
    label.set_xalign(0.0);
    label
}

fn group_header(
    inner: &Rc<Inner>,
    index: usize,
    name: &str,
    icon: Option<&str>,
    count: usize,
    collapsed: bool,
) -> gtk4::Box {
    let head = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    head.add_css_class("group-head");
    head.add_css_class(&format!("grp-{index}"));
    crate::chrome::set_tooltip(&head, name);
    let chevron = gtk4::Image::from_icon_name(if collapsed {
        "korterm-tabler-chevron-right-symbolic"
    } else {
        "korterm-tabler-chevron-down-symbolic"
    });
    chevron.add_css_class("group-chevron");
    tabler_icons::apply_role(&chevron, tabler_icons::Role::Action);
    head.append(&chevron);
    let icon = icon
        .and_then(|icon| tabler_icons::role_image(icon, tabler_icons::Role::Action))
        .unwrap_or_else(|| tabler_icons::named_image("korterm-tabler-folder-symbolic"));
    icon.add_css_class("group-icon");
    head.append(&icon);
    let label = gtk4::Label::new(Some(name));
    label.add_css_class("group-title");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(pango::EllipsizeMode::End);
    head.append(&label);
    let counter = gtk4::Label::new(Some(&count.to_string()));
    counter.add_css_class("group-count");
    head.append(&counter);
    let sequence = Rc::new(RefCell::new(HeaderSequence::default()));
    enable_group_drag(inner, &head, name, sequence.clone());

    let click = gtk4::GestureClick::new();
    click.set_button(0);
    click.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let sequence = sequence.clone();
        click.connect_pressed(move |_, _, x, y| {
            let mut sequence = sequence.borrow_mut();
            sequence.press();
            sequence.origin = (x, y);
        });
    }
    let weak = Rc::downgrade(inner);
    let name = name.to_string();
    let target = head.downgrade();
    let motion = gtk4::EventControllerMotion::new();
    {
        let sequence = sequence.clone();
        let target = head.downgrade();
        motion.connect_motion(move |_, x, y| {
            let Some(head) = target.upgrade() else {
                return;
            };
            let mut sequence = sequence.borrow_mut();
            let (sx, sy) = sequence.origin;
            if sequence.pressed
                && head.drag_check_threshold(sx as i32, sy as i32, x as i32, y as i32)
            {
                sequence.dragged = true;
                trace(sequence.token, "group motion threshold-crossed");
            }
        });
    }
    head.add_controller(motion);
    click.connect_released(move |gesture, _, x, y| {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        if let Some(head) = target.upgrade() {
            let mut sequence = sequence.borrow_mut();
            let (sx, sy) = sequence.origin;
            if head.drag_check_threshold(sx as i32, sy as i32, x as i32, y as i32) {
                sequence.dragged = true;
            }
        }
        match gesture.current_button() {
            1 if sequence.borrow_mut().release() => toggle_group(&inner, &name),
            3 => {
                if let Some(head) = target.upgrade() {
                    group_menu(&inner, &head, x, y, &name);
                }
            }
            _ => {}
        }
    });
    head.add_controller(click);
    head
}

fn scroll_step(y: f64, height: f64) -> f64 {
    if height <= 0.0 || y < 0.0 || y > height {
        0.0
    } else if y < 32.0 {
        -12.0
    } else if y > height - 32.0 {
        12.0
    } else {
        0.0
    }
}

fn install_autoscroll(inner: &Rc<Inner>) {
    let motion = gtk4::DropControllerMotion::new();
    let step = Rc::new(Cell::new(0.0));
    let running = Rc::new(Cell::new(false));
    let weak = Rc::downgrade(inner);
    let direction = step.clone();
    motion.connect_motion(move |_, _, y| {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        step.set(scroll_step(y, f64::from(inner.scroll.height())));
        if step.get() == 0.0 || running.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&inner);
        let step = step.clone();
        let running = running.clone();
        glib::timeout_add_local(Duration::from_millis(30), move || {
            let Some(inner) = weak.upgrade() else {
                running.set(false);
                return glib::ControlFlow::Break;
            };
            if !inner.dragging.get() || !inner.widget.is_mapped() || step.get() == 0.0 {
                running.set(false);
                return glib::ControlFlow::Break;
            }
            let adjustment = inner.scroll.vadjustment();
            let maximum = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
            adjustment
                .set_value((adjustment.value() + step.get()).clamp(adjustment.lower(), maximum));
            glib::ControlFlow::Continue
        });
    });
    motion.connect_leave(move |_| direction.set(0.0));
    inner.scroll.add_controller(motion);
}

fn trace_target(target: &gtk4::DropTarget, kind: &'static str) {
    // Return-valued DropTarget signals stop at the first handler, even when it returns
    // false/empty. Observing them here would suppress GTK's format check and the real
    // enter/motion/drop handlers (including markers). Observe only void signals.
    target.connect_current_drop_notify(move |target| {
        trace(
            0,
            &format!("target {kind} active={}", target.current_drop().is_some()),
        );
    });
    target.connect_leave(move |_| trace(0, &format!("target {kind} leave")));
}

fn clear_markers(widget: &gtk4::Widget) {
    for class in ["drop", "drop-before", "drop-after"] {
        widget.remove_css_class(class);
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        child = current.next_sibling();
        clear_markers(&current);
    }
}

fn finish_drag(inner: &Rc<Inner>) {
    if !inner.dragging.replace(false) {
        return;
    }
    trace(0, "drag cleanup");
    clear_markers(inner.list.upcast_ref());
    // Keep source widgets alive until GDK has finished dispatching the drag signals.
    let weak = Rc::downgrade(inner);
    glib::idle_add_local_once(move || {
        if let Some(inner) = weak.upgrade() {
            if inner.dragging.get() {
                return;
            }
            let rebuild_pending = inner.deferred_rebuild.replace(false);
            if inner.deferred_reload.replace(false) {
                reload(&inner);
            } else if rebuild_pending {
                rebuild(&inner);
            }
        }
    });
}

fn track_drag(inner: &Rc<Inner>, source: &gtk4::DragSource) {
    let weak = Rc::downgrade(inner);
    source.connect_drag_begin(move |_, _| {
        trace(0, "source drag-begin");
        if let Some(inner) = weak.upgrade() {
            inner.dragging.set(true);
        }
    });
    let weak = Rc::downgrade(inner);
    source.connect_drag_cancel(move |_, _, reason| {
        trace(0, &format!("source drag-cancel reason={reason:?}"));
        if let Some(inner) = weak.upgrade() {
            finish_drag(&inner);
        }
        false
    });
    let weak = Rc::downgrade(inner);
    source.connect_drag_end(move |_, _, _| {
        trace(0, "source drag-end");
        if let Some(inner) = weak.upgrade() {
            finish_drag(&inner);
        }
    });
}

fn enable_group_drag(
    inner: &Rc<Inner>,
    head: &gtk4::Box,
    name: &str,
    sequence: Rc<RefCell<HeaderSequence>>,
) {
    let drag = gtk4::DragSource::new();
    // Buttons and click gestures otherwise claim the press before DragSource sees a drag.
    drag.set_propagation_phase(gtk4::PropagationPhase::Capture);
    drag.set_actions(gdk::DragAction::MOVE);
    {
        let name = name.to_string();
        drag.connect_prepare(move |_, _, _| {
            let mut sequence = sequence.borrow_mut();
            sequence.dragged = true;
            trace(sequence.token, "group prepare threshold-crossed");
            Some(gdk::ContentProvider::for_value(
                &GroupDrag(name.clone()).to_value(),
            ))
        });
    }
    {
        let target = head.downgrade();
        drag.connect_drag_begin(move |source, _| {
            if let Some(head) = target.upgrade() {
                source.set_icon(Some(&gtk4::WidgetPaintable::new(Some(&head))), 0, 0);
            }
        });
    }
    track_drag(inner, &drag);
    head.add_controller(drag);

    let drop = gtk4::DropTarget::new(GroupDrag::static_type(), gdk::DragAction::MOVE);
    trace_target(&drop, "group");
    {
        let target = head.downgrade();
        drop.connect_motion(move |_, _, y| {
            let Some(head) = target.upgrade() else {
                return gdk::DragAction::empty();
            };
            mark_group_drop_half(&head, y);
            gdk::DragAction::MOVE
        });
    }
    {
        let target = head.downgrade();
        drop.connect_leave(move |_| {
            if let Some(head) = target.upgrade() {
                clear_group_drop_marker(&head);
            }
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let target = head.downgrade();
        let target_name = name.to_string();
        drop.connect_drop(move |_, value, _, y| {
            let (Some(inner), Some(head), Ok(GroupDrag(source))) =
                (weak.upgrade(), target.upgrade(), value.get::<GroupDrag>())
            else {
                return false;
            };
            let after = mark_group_drop_half(&head, y);
            clear_group_drop_marker(&head);
            let target_name = target_name.clone();
            glib::idle_add_local_once(move || {
                move_group_next_to(&inner, &source, &target_name, after)
            });
            true
        });
    }
    head.add_controller(drop);
}

fn mark_group_drop_half(head: &gtk4::Box, y: f64) -> bool {
    let after = y >= f64::from(head.height().max(1)) / 2.0;
    head.remove_css_class(if after { "drop-before" } else { "drop-after" });
    head.add_css_class(if after { "drop-after" } else { "drop-before" });
    after
}

fn clear_group_drop_marker(head: &gtk4::Box) {
    head.remove_css_class("drop-before");
    head.remove_css_class("drop-after");
}

fn move_group_next_to(inner: &Rc<Inner>, name: &str, target: &str, after: bool) {
    if name == target {
        return;
    }
    let Some(paths) = paths(inner) else {
        return;
    };
    trace(0, "group save request");
    let result = store::update_meta(&paths, |meta| {
        meta.reorder_group(name, target, after);
        Ok(())
    });
    trace(
        0,
        if result.is_ok() {
            "group save complete"
        } else {
            "group save failed"
        },
    );
    match result {
        Ok(()) => reload(inner),
        Err(err) => report(
            inner,
            text("The group was not moved", "Не удалось переместить группу"),
            &err.to_string(),
        ),
    }
}

fn card_text(host: &Host) -> String {
    let mut text = host.target();
    if let Some(jump) = &host.jump {
        text.push_str(&format!("  ↪ {jump}"));
    }
    text
}

fn base_card(title: &str, subtitle: &str, has_password: bool, icon: Option<&str>) -> gtk4::Box {
    let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    card.add_css_class("host-card");
    if let Some(image) =
        icon.and_then(|name| tabler_icons::role_image(name, tabler_icons::Role::Host))
    {
        image.set_valign(gtk4::Align::Center);
        card.append(&image);
    }
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
    content.set_hexpand(true);
    let name = gtk4::Label::new(Some(title));
    name.add_css_class("host-name");
    name.set_xalign(0.0);
    name.set_hexpand(true);
    name.set_ellipsize(pango::EllipsizeMode::End);
    // A key on the card says a password is saved for the host.
    let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    top.append(&name);
    if has_password {
        let key = tabler_icons::named_image("korterm-tabler-key-symbolic");
        key.add_css_class("host-key");
        crate::chrome::set_tooltip(
            &key,
            text(
                "A password is saved for this host",
                "Для этого узла сохранён пароль",
            ),
        );
        top.append(&key);
    }
    let address = gtk4::Label::new(Some(subtitle));
    address.add_css_class("host-addr");
    address.set_xalign(0.0);
    address.set_ellipsize(pango::EllipsizeMode::End);
    content.append(&top);
    content.append(&address);
    card.append(&content);
    card
}

fn card(inner: &Rc<Inner>, entry: &Entry, group: Option<usize>, selected: bool) -> gtk4::Box {
    let host = &entry.host;
    let icon = inner
        .state
        .borrow()
        .inventory
        .meta
        .icon_of(&host.name)
        .map(str::to_string);
    let card = base_card(
        &host.name,
        &card_text(host),
        entry.password.is_some(),
        icon.as_deref(),
    );
    if let Some(index) = group {
        card.add_css_class("grouped");
        card.add_css_class(&format!("grp-{index}"));
    }
    if selected {
        card.add_css_class("selected");
    }
    card.set_focusable(true);
    let mut tip = card_text(host);
    if let Some(key) = &host.identity_file {
        tip.push_str(&format!("\n{}: {}", text("key", "ключ"), key.display()));
    }
    match entry.password {
        Some(PasswordWhere::Keyring) => tip.push_str(text(
            "\nPassword: saved in the keyring",
            "\nПароль: сохранён в хранилище ключей",
        )),
        None => {}
    }
    if !entry.editable {
        tip.push_str(text(
            "\nShares a Host line with other hosts; edit ~/.ssh/config by hand.",
            "\nНаходится в одной строке Host с другими узлами; измените ~/.ssh/config \
             вручную.",
        ));
    }
    crate::chrome::set_tooltip(&card, &tip);
    inner
        .cards
        .borrow_mut()
        .push((host.name.clone(), card.clone()));

    let click = gtk4::GestureClick::new();
    click.set_button(0);
    {
        let weak = Rc::downgrade(inner);
        let name = host.name.clone();
        let target = card.downgrade();
        click.connect_pressed(move |gesture, presses, x, y| {
            let (Some(inner), Some(card)) = (weak.upgrade(), target.upgrade()) else {
                return;
            };
            match gesture.current_button() {
                1 => {
                    select(&inner, &name);
                    card.grab_focus();
                    if presses >= 2 {
                        connect(&inner, &name);
                    }
                }
                3 => {
                    select(&inner, &name);
                    card.grab_focus();
                    host_menu(&inner, &card, x, y, &name);
                }
                _ => {}
            }
        });
    }
    card.add_controller(click);

    // The card can be dragged onto a group; what travels is the host's name.
    let drag = gtk4::DragSource::new();
    // Buttons and click gestures otherwise claim the press before DragSource sees a drag.
    drag.set_propagation_phase(gtk4::PropagationPhase::Capture);
    drag.set_actions(gdk::DragAction::MOVE);
    {
        let name = host.name.clone();
        drag.connect_prepare(move |_, _, _| {
            INTERACTION_TOKEN.with(|token| token.set(glib::monotonic_time() as u64));
            trace(0, "host prepare");
            Some(gdk::ContentProvider::for_value(&name.to_value()))
        });
        let target = card.downgrade();
        drag.connect_drag_begin(move |source, _| {
            if let Some(card) = target.upgrade() {
                source.set_icon(Some(&gtk4::WidgetPaintable::new(Some(&card))), 0, 0);
            }
        });
    }
    track_drag(inner, &drag);
    card.add_controller(drag);

    // A host dropped right on this card joins its group (if different) and sits next to it, in
    // the SSH config's own order.
    {
        let weak = Rc::downgrade(inner);
        let target_name = host.name.clone();
        accept_reorder(&card, move |name, after| {
            if let Some(inner) = weak.upgrade() {
                drop_on_card(&inner, &name, &target_name, after);
            }
        });
    }

    let keys = gtk4::EventControllerKey::new();
    {
        let weak = Rc::downgrade(inner);
        let name = host.name.clone();
        keys.connect_key_pressed(move |_, key, keycode, state| {
            let Some(inner) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if let Some(direction) = arrow_direction(key, state) {
                if !inner.dragging.get() {
                    select(&inner, &name);
                }
                move_selection(&inner, direction, true);
                return glib::Propagation::Stop;
            }
            // Ctrl+E (and nothing else held) on the letter's hardware key, so it works in any
            // layout, with Caps Lock too. The shortcut controller handles function keys.
            let held = state
                & (gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK);
            let latin = crate::input::latin_keyval(&inner.widget.display(), keycode, key, state);
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter => connect(&inner, &name),
                _ if latin.to_lower() == gdk::Key::e && held == gdk::ModifierType::CONTROL_MASK => {
                    edit_host(&inner, &name)
                }
                gdk::Key::Delete => delete_host(&inner, &name),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
    }
    card.add_controller(keys);
    card
}

/// The card offered when nothing matches but the text is an address: it connects to it.
fn quick_card(inner: &Rc<Inner>, host: Host) -> gtk4::Box {
    let title = if is_russian() {
        format!("Подключиться к {}", host.name)
    } else {
        format!("Connect to {}", host.name)
    };
    let card = base_card(
        &title,
        text("Not in your list", "Нет в списке"),
        false,
        None,
    );
    card.add_css_class("quick");
    card.set_focusable(true);
    let click = gtk4::GestureClick::new();
    let weak = Rc::downgrade(inner);
    click.connect_pressed(move |_, _, _, _| {
        if let Some(inner) = weak.upgrade() {
            connect_host(&inner, &host);
        }
    });
    card.add_controller(click);
    card
}

fn select(inner: &Rc<Inner>, name: &str) {
    inner
        .scroll_revision
        .set(inner.scroll_revision.get().wrapping_add(1));
    inner.state.borrow_mut().selected = Some(name.to_string());
    for (card_name, card) in inner.cards.borrow().iter() {
        if card_name == name {
            card.add_css_class("selected");
        } else {
            card.remove_css_class("selected");
        }
    }
}

fn arrow_direction(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<i32> {
    if modifiers.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK
            | gdk::ModifierType::SHIFT_MASK,
    ) {
        return None;
    }
    match key {
        gdk::Key::Down | gdk::Key::KP_Down => Some(1),
        gdk::Key::Up | gdk::Key::KP_Up => Some(-1),
        _ => None,
    }
}

fn move_selection(inner: &Rc<Inner>, direction: i32, focus_card: bool) {
    if inner.dragging.get() {
        return;
    }
    flush_search(inner);
    let destination = {
        let cards = inner.cards.borrow();
        let state = inner.state.borrow();
        let current = cards
            .iter()
            .position(|(name, _)| Some(name) == state.selected.as_ref());
        selection_index(current, cards.len(), direction).map(|index| cards[index].clone())
    };
    let Some((name, card)) = destination else {
        return;
    };
    select(inner, &name);
    if focus_card {
        card.grab_focus();
    }
    reveal_selection(inner);
    if inner.selection_scroll_tick.borrow().is_some() {
        return;
    }
    let weak = Rc::downgrade(inner);
    let first_tick = Cell::new(true);
    let tick = inner.list.add_tick_callback(move |_, _| {
        let Some(inner) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if first_tick.replace(false) {
            return glib::ControlFlow::Continue;
        }
        inner.selection_scroll_tick.borrow_mut().take();
        if inner.widget.is_mapped() {
            reveal_selection(&inner);
        }
        glib::ControlFlow::Break
    });
    *inner.selection_scroll_tick.borrow_mut() = Some(tick);
}

fn cancel_selection_scroll(inner: &Inner) {
    if let Some(tick) = inner.selection_scroll_tick.borrow_mut().take() {
        tick.remove();
    }
}

fn reveal_selection(inner: &Inner) {
    let selected = inner.state.borrow().selected.clone();
    let cards = inner.cards.borrow();
    let Some((_, card)) = cards
        .iter()
        .find(|(name, _)| Some(name) == selected.as_ref())
    else {
        return;
    };
    let Some(bounds) = card.compute_bounds(&inner.list) else {
        return;
    };
    inner.scroll.vadjustment().clamp_page(
        f64::from(bounds.y()),
        f64::from(bounds.y() + bounds.height()),
    );
}

fn find(inner: &Rc<Inner>, name: &str) -> Option<Entry> {
    inner
        .state
        .borrow()
        .inventory
        .entries
        .iter()
        .find(|e| e.host.name == name)
        .cloned()
}

fn connect(inner: &Rc<Inner>, name: &str) {
    if let Some(entry) = find(inner, name) {
        connect_host(inner, &entry.host);
    }
}

/// The colour of the stripe on a tab that connects to `host`: its group's, or a neutral one.
fn accent_for(inner: &Rc<Inner>, host: &Host) -> String {
    let state = inner.state.borrow();
    let meta = &state.inventory.meta;
    host.group
        .as_deref()
        .filter(|group| meta.group(group).is_some())
        .map_or_else(|| DEFAULT_ACCENT.to_string(), |group| meta.color_of(group))
}

/// Opens a tab to `host`, with its saved password if it has one: asked for from the keyring (which
/// may have to be unlocked, only for a host that is known to have one.
fn connect_host(inner: &Rc<Inner>, host: &Host) {
    let Some(ui) = ui(inner) else {
        return;
    };
    let accent = accent_for(inner, host);
    let entry = find(inner, &host.name);
    // A host of the SSH config is connected to by its name, so that ssh applies its whole block;
    // an address typed in the search field has no block, and is connected to as it is.
    let by_name = entry.is_some();
    let kept = entry.as_ref().and_then(|entry| entry.password);
    let identity_passphrase = entry
        .as_ref()
        .and_then(|entry| entry.identity_passphrase.clone())
        .filter(|binding| {
            host.identity_file
                .as_deref()
                .and_then(passwords::normalize_identity_path)
                .is_some_and(|path| path == binding.identity_file)
        });
    let paths = paths(inner);
    let host = host.clone();
    glib::spawn_future_local(async move {
        let (command, resolved) = if by_name {
            // What ssh will really use (account, host, route), for the title and for the
            // password prompt: a `Match` or `Host *` may change what this host's entry says.
            (host.alias_command(), resolve(&host.name).await)
        } else {
            (host.command(), None)
        };
        let secret = match (kept, &paths) {
            (Some(kept), Some(paths)) => match passwords::lookup(paths, &host.name, kept).await {
                Ok(secret) => secret,
                Err(err) => {
                    // The tab still opens; the password can be typed.
                    eprintln!(
                        "korterm: cannot read the saved password of {}: {err}",
                        host.name
                    );
                    None
                }
            },
            _ => None,
        };
        ui.open_host(
            &host,
            command,
            accent,
            secret,
            identity_passphrase,
            resolved,
        );
    });
}

/// Asks ssh what a name resolves to (`ssh -G -- name`); none if ssh cannot be run or fails.
async fn resolve(name: &str) -> Option<korterm_ssh::Resolved> {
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
    if !process.is_successful() {
        return None;
    }
    Some(korterm_ssh::parse_ssh_g(&output?))
}

/// Enter in the search field: the selected visible host, the first host, or the typed address.
fn quick_connect(inner: &Rc<Inner>) {
    if inner.dragging.get() {
        return;
    }
    flush_search(inner);
    let raw = inner.search.text().trim().to_string();
    let target = {
        let state = inner.state.borrow();
        quick_target(&state.inventory, &raw, state.selected.as_deref())
    };
    if let Some(host) = target {
        connect_host(inner, &host);
    }
}

fn parent_window(inner: &Rc<Inner>) -> Option<gtk4::Window> {
    ui(inner).map(|ui| ui.window.clone().upcast())
}

/// Tells the user why something did not work.
fn report(inner: &Rc<Inner>, message: &str, detail: &str) {
    eprintln!("korterm: {message}: {detail}");
    crate::modal::alert(parent_window(inner).as_ref(), message, detail);
}

fn group_names(inner: &Rc<Inner>) -> Vec<String> {
    inner
        .state
        .borrow()
        .inventory
        .meta
        .groups
        .iter()
        .map(|g| g.name.clone())
        .collect()
}

fn open_host_dialog(
    inner: &Rc<Inner>,
    editing: Option<String>,
    initial: Host,
    editable: bool,
    password: Option<PasswordWhere>,
    identity_passphrase: Option<IdentityPassphrase>,
) {
    let (Some(parent), Some(paths)) = (parent_window(inner), paths(inner)) else {
        return;
    };
    host_dialog(HostForm {
        parent,
        paths,
        editing,
        initial,
        editable,
        groups: group_names(inner),
        password,
        identity_passphrase,
        done: bind(inner, reload),
    });
}

fn new_host(inner: &Rc<Inner>, group: Option<String>) {
    let initial = Host {
        group,
        ..Host::default()
    };
    open_host_dialog(inner, None, initial, true, None, None);
}

fn edit_host(inner: &Rc<Inner>, name: &str) {
    if let Some(entry) = find(inner, name) {
        open_host_dialog(
            inner,
            Some(name.to_string()),
            entry.host,
            entry.editable,
            entry.password,
            entry.identity_passphrase,
        );
    }
}

fn duplicate_host(inner: &Rc<Inner>, name: &str) {
    let Some(entry) = find(inner, name) else {
        return;
    };
    let taken = inventory(inner);
    let copy = (1..)
        .map(|n| {
            if n == 1 {
                format!("{name}-copy")
            } else {
                format!("{name}-copy-{n}")
            }
        })
        .find(|candidate| taken.find(candidate).is_none())
        .unwrap_or_default();
    let initial = Host {
        name: copy,
        ..entry.host
    };
    // A copy starts without the password: it is another host, and takes its own.
    open_host_dialog(inner, None, initial, true, None, None);
}

fn delete_host(inner: &Rc<Inner>, name: &str) {
    let (Some(ui), Some(paths)) = (ui(inner), paths(inner)) else {
        return;
    };
    // Hosts that share a Host line cannot be removed without removing the others.
    if find(inner, name).is_some_and(|e| !e.editable) {
        return;
    }
    let dependents: Vec<String> = inventory(inner)
        .entries
        .iter()
        .filter(|e| e.host.name != name && jumps_through(&e.host, name))
        .map(|e| e.host.name.clone())
        .collect();
    let mut detail = String::from(text(
        "Its block is removed from ~/.ssh/config. A copy of the file as it was before this \
         session's changes is kept as config.korterm.bak.",
        "Его блок будет удалён из ~/.ssh/config. Копия файла до изменений в этом сеансе \
         сохранится как config.korterm.bak.",
    ));
    if !dependents.is_empty() {
        detail.push_str(&if is_russian() {
            format!(
                "\n\nЭти узлы подключаются через него и перестанут работать: {}.",
                name_list(dependents.iter().map(String::as_str))
            )
        } else {
            format!(
                "\n\nThese hosts connect through it and will stop working: {}.",
                name_list(dependents.iter().map(String::as_str))
            )
        });
    }
    let entry = find(inner, name);
    let kept = entry.as_ref().and_then(|entry| entry.password);
    let identity_passphrase = entry.and_then(|entry| entry.identity_passphrase);
    let name = name.to_string();
    let weak = Rc::downgrade(inner);
    let question = if is_russian() {
        format!("Удалить узел «{name}»?")
    } else {
        format!("Delete host “{name}”?")
    };
    ui.ask(
        &question,
        &detail,
        text("Delete", "Удалить"),
        Rc::new(move |_ui: &Ui| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let (paths, name) = (paths.clone(), name.clone());
            let identity_passphrase = identity_passphrase.clone();
            glib::spawn_future_local(async move {
                // Read both credentials first so every later failure can put earlier deletions
                // back. A host must not remain after a partial credential deletion.
                let identity_secret = match identity_passphrase.as_ref() {
                    Some(binding) => {
                        match passwords::lookup_identity_passphrase(&name, binding).await {
                            Ok(secret) => secret,
                            Err(err) => {
                                report(
                                    &inner,
                                    text("The host was not deleted", "Не удалось удалить узел"),
                                    &if is_russian() {
                                        format!(
                                            "Не удалось прочитать его ключевую фразу для отката: \
                                             {err}"
                                        )
                                    } else {
                                        format!(
                                            "Its key passphrase could not be read for rollback: \
                                             {err}"
                                        )
                                    },
                                );
                                return;
                            }
                        }
                    }
                    None => None,
                };
                let password_secret = match kept {
                    Some(where_kept) => match passwords::lookup(&paths, &name, where_kept).await {
                        Ok(secret) => secret,
                        Err(err) => {
                            report(
                                &inner,
                                text("The host was not deleted", "Не удалось удалить узел"),
                                &if is_russian() {
                                    format!("Не удалось прочитать его пароль для отката: {err}")
                                } else {
                                    format!("Its password could not be read for rollback: {err}")
                                },
                            );
                            return;
                        }
                    },
                    None => None,
                };

                if let Some(binding) = identity_passphrase.as_ref() {
                    if let Err(err) =
                        passwords::forget_identity_passphrase(&paths, &name, Some(binding)).await
                    {
                        report(
                            &inner,
                            text("The host was not deleted", "Не удалось удалить узел"),
                            &if is_russian() {
                                format!("Не удалось удалить его ключевую фразу: {err}")
                            } else {
                                format!("Its key passphrase could not be deleted: {err}")
                            },
                        );
                        return;
                    }
                }
                if kept.is_some() {
                    if let Err(err) = passwords::forget(&paths, &name, kept).await {
                        let rollback = if let (Some(binding), Some(secret)) =
                            (identity_passphrase.as_ref(), identity_secret.as_ref())
                        {
                            passwords::restore_identity_passphrase(&paths, &name, binding, secret)
                                .await
                                .err()
                        } else {
                            None
                        };
                        let suffix = rollback.map_or_else(String::new, |rollback| {
                            if is_russian() {
                                format!(" Также не удалось откатить ключевую фразу: {rollback}")
                            } else {
                                format!(" The key passphrase rollback also failed: {rollback}")
                            }
                        });
                        report(
                            &inner,
                            text("The host was not deleted", "Не удалось удалить узел"),
                            &if is_russian() {
                                format!("Не удалось удалить его пароль: {err}.{suffix}")
                            } else {
                                format!("Its password could not be deleted: {err}.{suffix}")
                            },
                        );
                        return;
                    }
                }
                match store::delete_host(&paths, &name) {
                    Ok(()) => reload(&inner),
                    Err(err) => {
                        let mut rollbacks = Vec::new();
                        if let (Some(_where_kept), Some(secret)) = (kept, password_secret.as_ref())
                        {
                            if let Err(rollback) = passwords::save(&paths, &name, secret).await {
                                rollbacks.push(if is_russian() {
                                    format!("не удалось восстановить пароль: {rollback}")
                                } else {
                                    format!("password restore failed: {rollback}")
                                });
                            }
                        }
                        if let (Some(binding), Some(secret)) =
                            (identity_passphrase.as_ref(), identity_secret.as_ref())
                        {
                            if let Err(rollback) = passwords::restore_identity_passphrase(
                                &paths, &name, binding, secret,
                            )
                            .await
                            {
                                rollbacks.push(if is_russian() {
                                    format!("не удалось восстановить ключевую фразу: {rollback}")
                                } else {
                                    format!("key passphrase restore failed: {rollback}")
                                });
                            }
                        }
                        let suffix = if rollbacks.is_empty() {
                            String::new()
                        } else if is_russian() {
                            format!(" Проблемы при откате: {}.", rollbacks.join("; "))
                        } else {
                            format!(" Rollback problems: {}.", rollbacks.join("; "))
                        };
                        report(
                            &inner,
                            text("The host was not deleted", "Не удалось удалить узел"),
                            &format!("{err}.{suffix}"),
                        );
                    }
                }
            });
        }),
    );
}

/// Whether `host` reaches its destination through the host called `name`.
fn jumps_through(host: &Host, name: &str) -> bool {
    host.jump.as_deref().is_some_and(|jump| {
        jump.split(',').any(|hop| {
            let rest = hop.split_once('@').map_or(hop, |(_, rest)| rest);
            let hop_host = match rest.rsplit_once(':') {
                Some((h, port)) if !h.contains(':') && port.chars().all(|c| c.is_ascii_digit()) => {
                    h
                }
                _ => rest,
            };
            hop_host == name
        })
    })
}

/// Opens the host's files in a file manager, through an `sftp://` address: with the program the
/// SSH hosts plugin is set to use, or with whatever the system uses for such addresses.
fn open_sftp(inner: &Rc<Inner>, name: &str) {
    let Some(entry) = find(inner, name) else {
        return;
    };
    // Every host in the list comes from the SSH config, so it goes by its name.
    open_in_file_manager(inner, &entry.host.sftp_uri(true));
}

fn open_in_file_manager(inner: &Rc<Inner>, uri: &str) {
    let Some(ui) = ui(inner) else {
        return;
    };
    let command = ui
        .terminal
        .borrow()
        .settings
        .ssh_file_manager
        .trim()
        .to_string();
    let launched = if command.is_empty() {
        let context = gtk4::prelude::WidgetExt::display(&ui.window).app_launch_context();
        crate::file_manager::open(uri, Some(&context))
    } else {
        launch_program(&command, uri)
    };
    if let Err(err) = launched {
        report(
            inner,
            text(
                "The file manager could not be opened",
                "Не удалось открыть файловый менеджер",
            ),
            &format!(
                "{err}\n\n{}",
                text(
                    "Choose a file manager in Preferences → Plugins → SSH hosts (the gear).",
                    "Выберите файловый менеджер в разделе Настройки → Плагины → Узлы SSH \
                     (шестерёнка).",
                )
            ),
        );
    }
}

/// Runs `command` (a program with the arguments it should get, split as a shell would split them
/// but without running one, and a leading `~/` meaning the home directory) with `uri` added as
/// the last argument.
fn launch_program(command: &str, uri: &str) -> Result<(), String> {
    let mut argv = glib::shell_parse_argv(command)
        .map_err(|err| format!("{command}: {err}"))?
        .into_iter();
    let Some(program) = argv.next() else {
        return Err(text("no program is set", "программа не указана").to_string());
    };
    let program = match program.to_str().and_then(|p| p.strip_prefix("~/")) {
        Some(rest) => std::env::var_os("HOME")
            .map(|home| std::path::Path::new(&home).join(rest).into_os_string())
            .unwrap_or(program),
        None => program,
    };
    let mut child = std::process::Command::new(&program)
        .args(argv)
        .arg(uri)
        .spawn()
        .map_err(|err| format!("{}: {err}", program.to_string_lossy()))?;
    // Reaped in the background, so it does not linger as a zombie when it ends.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn copy_text(inner: &Rc<Inner>, text: &str) {
    inner.widget.clipboard().set_text(text);
}

fn move_to_group(inner: &Rc<Inner>, name: &str, group: Option<&str>) {
    let Some(paths) = paths(inner) else {
        return;
    };
    let result = store::update_meta(&paths, |meta| {
        meta.set_group(name, group);
        Ok(())
    });
    match result {
        Ok(()) => reload(inner),
        Err(err) => report(
            inner,
            text("The host was not moved", "Не удалось переместить узел"),
            &err.to_string(),
        ),
    }
}

/// Moves `name` next to `target`: joins `target`'s group, if different, and takes the position
/// just before or after it in the SSH config's own order. For a host dropped directly on
/// `target`'s card (see `accept_reorder`); same host is a no-op.
fn drop_on_card(inner: &Rc<Inner>, name: &str, target: &str, after: bool) {
    if name == target {
        return;
    }
    let Some(paths) = paths(inner) else {
        return;
    };
    let target_group = find(inner, target).and_then(|e| e.host.group);
    match store::reorder_and_regroup(&paths, name, target, after, target_group.as_deref()) {
        Ok(()) => reload(inner),
        Err(err) => report(
            inner,
            text("The host was not moved", "Не удалось переместить узел"),
            &err.to_string(),
        ),
    }
}

fn set_host_icon(inner: &Rc<Inner>, name: &str) {
    let current = inner
        .state
        .borrow()
        .inventory
        .meta
        .icon_of(name)
        .map(str::to_string);
    let weak = Rc::downgrade(inner);
    let name = name.to_string();
    tabler_icons::pick(
        parent_window(inner).as_ref(),
        current.as_deref(),
        move |selected| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let Some(paths) = paths(&inner) else {
                return;
            };
            match Inventory::load(&paths) {
                Ok(inventory) if inventory.find(&name).is_none() => {
                    report(
                        &inner,
                        text(
                            "Could not set the host icon",
                            "Не удалось назначить значок узла",
                        ),
                        text(
                            "The host is no longer in the SSH configuration",
                            "Узла больше нет в конфигурации SSH",
                        ),
                    );
                    reload(&inner);
                    return;
                }
                Err(err) => {
                    report(
                        &inner,
                        text(
                            "Could not set the host icon",
                            "Не удалось назначить значок узла",
                        ),
                        &err.to_string(),
                    );
                    return;
                }
                Ok(_) => {}
            }
            match store::update_meta(&paths, |meta| {
                meta.set_icon(&name, selected.as_deref());
                Ok(())
            }) {
                Ok(()) => reload(&inner),
                Err(err) => report(
                    &inner,
                    text(
                        "Could not set the host icon",
                        "Не удалось назначить значок узла",
                    ),
                    &err.to_string(),
                ),
            }
        },
    );
}

fn host_menu(inner: &Rc<Inner>, card: &gtk4::Box, x: f64, y: f64, name: &str) {
    let Some(entry) = find(inner, name) else {
        return;
    };
    let host = entry.host.clone();
    let on = |f: fn(&Rc<Inner>, &str)| {
        let name = name.to_string();
        bind(inner, move |inner| f(inner, &name))
    };
    let mut items = vec![
        item(
            text("Connect", "Подключиться"),
            "korterm-tabler-server-symbolic",
            on(connect),
        ),
        item(
            text(
                "Open SFTP in file manager",
                "Открыть SFTP в файловом менеджере",
            ),
            "korterm-tabler-folder-share-symbolic",
            on(open_sftp),
        ),
        MenuItem::Separator,
        item(
            text("Edit…", "Редактировать…"),
            "korterm-tabler-edit-symbolic",
            on(edit_host),
        ),
        item(
            text("Set icon…", "Выбрать значок…"),
            "korterm-tabler-icons-symbolic",
            on(set_host_icon),
        ),
    ];
    if entry.editable {
        items.push(item(
            text("Duplicate…", "Дублировать…"),
            "korterm-tabler-copy-symbolic",
            on(duplicate_host),
        ));
    }
    {
        let weak = Rc::downgrade(inner);
        let name = name.to_string();
        let target = card.downgrade();
        items.push(item(
            text("Move to group…", "Переместить в группу…"),
            "korterm-tabler-folder-symbolic",
            Rc::new(move || {
                if let (Some(inner), Some(card)) = (weak.upgrade(), target.upgrade()) {
                    move_menu(&inner, &card, x, y, &name);
                }
            }),
        ));
    }
    items.push(MenuItem::Separator);
    {
        let address = host.target();
        let weak = Rc::downgrade(inner);
        items.push(item(
            text("Copy address", "Копировать адрес"),
            "korterm-tabler-copy-symbolic",
            Rc::new(move || {
                if let Some(inner) = weak.upgrade() {
                    copy_text(&inner, &address);
                }
            }),
        ));
        let command = host.command_line();
        let weak = Rc::downgrade(inner);
        items.push(item(
            text("Copy ssh command", "Копировать команду ssh"),
            "korterm-tabler-terminal-2-symbolic",
            Rc::new(move || {
                if let Some(inner) = weak.upgrade() {
                    copy_text(&inner, &command);
                }
            }),
        ));
    }
    if entry.editable {
        items.push(MenuItem::Separator);
        items.push(danger(
            text("Delete…", "Удалить…"),
            "korterm-tabler-trash-symbolic",
            on(delete_host),
        ));
    }
    popup_menu(card, x, y, items);
}

/// The group choices for a host, as a second menu at the same place.
fn move_menu(inner: &Rc<Inner>, card: &gtk4::Box, x: f64, y: f64, name: &str) {
    let current = find(inner, name).and_then(|e| e.host.group);
    let mut items = Vec::new();
    for group in group_names(inner) {
        if current.as_deref() == Some(group.as_str()) {
            continue;
        }
        let weak = Rc::downgrade(inner);
        let host = name.to_string();
        let target = group.clone();
        items.push(item(
            &group,
            "korterm-tabler-folder-symbolic",
            Rc::new(move || {
                if let Some(inner) = weak.upgrade() {
                    move_to_group(&inner, &host, Some(&target));
                }
            }),
        ));
    }
    if current.is_some() {
        let weak = Rc::downgrade(inner);
        let host = name.to_string();
        items.push(item(
            text("No group", "Без группы"),
            "korterm-tabler-circle-off-symbolic",
            Rc::new(move || {
                if let Some(inner) = weak.upgrade() {
                    move_to_group(&inner, &host, None);
                }
            }),
        ));
    }
    if items.is_empty() {
        items.push(item(
            text("No other groups yet", "Других групп пока нет"),
            "korterm-tabler-info-circle-symbolic",
            Rc::new(|| {}),
        ));
    }
    popup_menu(card, x, y, items);
}

fn open_group_dialog(inner: &Rc<Inner>, existing: Option<(String, Option<String>, String)>) {
    let (Some(parent), Some(paths)) = (parent_window(inner), paths(inner)) else {
        return;
    };
    group_dialog(GroupForm {
        parent,
        paths,
        existing,
        done: bind(inner, reload),
    });
}

fn new_group(inner: &Rc<Inner>) {
    open_group_dialog(inner, None);
}

fn apply_group_icon(
    meta: &mut Meta,
    expected: &Group,
    icon: Option<&str>,
) -> Result<(), korterm_ssh::Error> {
    if meta.group(&expected.name) != Some(expected) {
        return Err(korterm_ssh::Error::Invalid(
            text(
                "The group changed while the icon picker was open. Open the picker again.",
                "Группа изменилась, пока окно выбора значка было открыто. Откройте его снова.",
            )
            .to_string(),
        ));
    }
    meta.set_group_icon(&expected.name, icon)
}

fn set_group_icon(inner: &Rc<Inner>, name: &str) {
    let expected = inner.state.borrow().inventory.meta.group(name).cloned();
    let Some(expected) = expected else {
        return;
    };
    let current = expected.icon.clone();
    let weak = Rc::downgrade(inner);
    tabler_icons::pick(
        parent_window(inner).as_ref(),
        current.as_deref(),
        move |selected| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let Some(paths) = paths(&inner) else {
                return;
            };
            match store::update_meta(&paths, |meta| {
                apply_group_icon(meta, &expected, selected.as_deref())
            }) {
                Ok(()) => reload(&inner),
                Err(err) => report(
                    &inner,
                    text(
                        "Could not set the group icon",
                        "Не удалось назначить значок группы",
                    ),
                    &err.to_string(),
                ),
            }
        },
    );
}

fn group_menu(inner: &Rc<Inner>, head: &gtk4::Box, x: f64, y: f64, name: &str) {
    let on = |f: fn(&Rc<Inner>, &str)| {
        let name = name.to_string();
        bind(inner, move |inner| f(inner, &name))
    };
    let names = group_names(inner);
    let position = names.iter().position(|g| g == name);
    let mut items = vec![
        item(
            text("New host here…", "Новый узел в этой группе…"),
            "korterm-tabler-plus-symbolic",
            on(|inner, group| new_host(inner, Some(group.to_string()))),
        ),
        item(
            text("Edit group…", "Редактировать группу…"),
            "korterm-tabler-edit-symbolic",
            on(|inner, group| {
                let (color, shown) = {
                    let state = inner.state.borrow();
                    let meta = &state.inventory.meta;
                    (
                        meta.group(group).and_then(|g| g.color.clone()),
                        meta.color_of(group),
                    )
                };
                open_group_dialog(inner, Some((group.to_string(), color, shown)));
            }),
        ),
        item(
            text("Set icon…", "Выбрать значок…"),
            "korterm-tabler-icons-symbolic",
            on(set_group_icon),
        ),
    ];
    // Absent at either end, rather than shown and disabled, as the group-choice menu above
    // leaves out "No other groups yet" when there is nothing to offer.
    items.extend(move_items(
        position,
        names.len(),
        (
            text("Move up", "Переместить выше"),
            text("Move down", "Переместить ниже"),
        ),
        (
            "korterm-tabler-arrow-up-symbolic",
            "korterm-tabler-arrow-down-symbolic",
        ),
        on(move_group_up),
        on(move_group_down),
    ));
    items.push(MenuItem::Separator);
    items.push(danger(
        text("Delete group…", "Удалить группу…"),
        "korterm-tabler-trash-symbolic",
        on(delete_group),
    ));
    popup_menu(head, x, y, items);
}

/// Moves group `name` next to its neighbour at `names[at]` (the whole, current order): just
/// before it to move up, just after to move down. Does nothing if `name` or that neighbour is
/// not found, which only happens if the list changed between opening the menu and clicking it.
fn move_group(inner: &Rc<Inner>, name: &str, delta: isize) {
    let Some(paths) = paths(inner) else {
        return;
    };
    let names = group_names(inner);
    let Some(position) = names.iter().position(|g| g == name) else {
        return;
    };
    let Some(neighbor) = position
        .checked_add_signed(delta)
        .and_then(|i| names.get(i))
    else {
        return;
    };
    let result = store::update_meta(&paths, |meta| {
        meta.reorder_group(name, neighbor, delta > 0);
        Ok(())
    });
    match result {
        Ok(()) => reload(inner),
        Err(err) => report(
            inner,
            text("The group was not moved", "Не удалось переместить группу"),
            &err.to_string(),
        ),
    }
}

fn move_group_up(inner: &Rc<Inner>, name: &str) {
    move_group(inner, name, -1);
}

fn move_group_down(inner: &Rc<Inner>, name: &str) {
    move_group(inner, name, 1);
}

fn delete_group(inner: &Rc<Inner>, name: &str) {
    let (Some(ui), Some(paths)) = (ui(inner), paths(inner)) else {
        return;
    };
    let name = name.to_string();
    let weak = Rc::downgrade(inner);
    let question = if is_russian() {
        format!("Удалить группу «{name}»?")
    } else {
        format!("Delete group “{name}”?")
    };
    ui.ask(
        &question,
        text(
            "The hosts in it stay in your list, without a group.",
            "Её узлы останутся в списке без группы.",
        ),
        text("Delete", "Удалить"),
        Rc::new(move |_ui: &Ui| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let result = store::update_meta(&paths, |meta| {
                meta.remove_group(&name);
                Ok(())
            });
            match result {
                Ok(()) => reload(&inner),
                Err(err) => report(
                    &inner,
                    text("The group was not deleted", "Не удалось удалить группу"),
                    &err.to_string(),
                ),
            }
        }),
    );
}

fn toggle_group(inner: &Rc<Inner>, name: &str) {
    let Some(paths) = paths(inner) else {
        return;
    };
    let collapsed = inner
        .state
        .borrow()
        .inventory
        .meta
        .group(name)
        .is_some_and(|g| g.collapsed);
    let result = store::update_meta(&paths, |meta| {
        meta.set_collapsed(name, !collapsed);
        Ok(())
    });
    match result {
        Ok(()) => reload(inner),
        Err(err) => report(
            inner,
            text("The group was not changed", "Не удалось изменить группу"),
            &err.to_string(),
        ),
    }
}

fn set_all_collapsed(inner: &Rc<Inner>, collapsed: bool) {
    let Some(paths) = paths(inner) else {
        return;
    };
    let result = store::update_meta(&paths, |meta| {
        let names: Vec<String> = meta.groups.iter().map(|g| g.name.clone()).collect();
        for name in names {
            meta.set_collapsed(&name, collapsed);
        }
        Ok(())
    });
    match result {
        Ok(()) => reload(inner),
        Err(err) => report(
            inner,
            text("The groups were not changed", "Не удалось изменить группы"),
            &err.to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a GTK display; run only on the test VM"]
    fn gtk_hosts_width_survives_hide_before_save() {
        gtk4::init().expect("GTK display");
        let panel = HostsPanel::new();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path(), dir.path());
        let paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        paned.set_start_child(Some(&panel.widget));
        paned.set_end_child(Some(&gtk4::Label::new(Some("Terminal"))));
        paned.set_resize_start_child(false);
        paned.set_resize_end_child(true);
        *panel.inner.paned.borrow_mut() = Some(paned.downgrade());
        panel.inner.state.borrow_mut().paths = Some(paths.clone());
        let window = gtk4::Window::builder()
            .default_width(1100)
            .default_height(640)
            .child(&paned)
            .build();
        let wait_until = |ready: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !ready() {
                assert!(std::time::Instant::now() < deadline, "GTK layout timed out");
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        panel.toggle();
        window.present();
        wait_until(&|| panel.widget.is_mapped() && panel.widget.width() > 0);
        paned.set_position(420);
        schedule_width_save(&panel.inner);
        panel.hide();
        wait_until(&|| panel.inner.width_save_pending.get().is_none());
        assert_eq!(Meta::load(&paths.meta).unwrap().meta.panel_width, Some(420));

        paned.set_position(300);
        panel.toggle();
        wait_until(&|| panel.widget.is_mapped() && panel.widget.width() > 0);
        assert_eq!(paned.position(), 420);
        paned.set_position(450);
        schedule_width_save(&panel.inner);
        panel.flush_geometry();
        assert_eq!(Meta::load(&paths.meta).unwrap().meta.panel_width, Some(450));
        window.destroy();
    }

    #[test]
    #[ignore = "requires GTK; run alone under xvfb-run"]
    fn gtk_hosts_style_parses_without_warnings_and_clips() {
        gtk4::init().expect("GTK display");
        let provider = gtk4::CssProvider::new();
        let errors = Rc::new(RefCell::new(Vec::new()));
        let captured = errors.clone();
        provider.connect_parsing_error(move |_, _, error| {
            captured.borrow_mut().push(error.to_string());
        });
        provider.load_from_data(STYLE);
        provider.load_from_data(&colors_css(&Meta::default()));
        assert!(
            errors.borrow().is_empty(),
            "CSS parser warnings: {:?}",
            errors.borrow()
        );
        let panel = HostsPanel::new();
        assert_eq!(panel.widget.overflow(), gtk4::Overflow::Hidden);

        // The real, styled card boxes: grouped hosts indent on the left only; ungrouped hosts
        // keep the base margin on both sides.
        let inner = &panel.inner;
        inner.state.borrow_mut().inventory = inventory();
        let window = gtk4::Window::new();
        window.set_default_size(360, 400);
        window.set_child(Some(&panel.widget));
        panel.widget.set_visible(true);
        window.present();
        rebuild(inner);
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while std::time::Instant::now() < deadline {
            while context.pending() {
                context.iteration(false);
            }
            let laid_out =
                window.is_mapped() && inner.list.width() > 0 && inner.list.height() > 0 && {
                    let cards = inner.cards.borrow();
                    cards.len() == 3
                        && cards.iter().all(|(_, card)| {
                            let Some(parent) = card.parent() else {
                                return false;
                            };
                            parent.width() > 0 && card.width() > 0
                        })
                };
            if laid_out {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let settle = std::time::Instant::now() + Duration::from_millis(50);
        while std::time::Instant::now() < settle {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let margin = |name: &str| -> (i32, i32) {
            let cards = inner.cards.borrow();
            let (_, card) = cards.iter().find(|(n, _)| n == name).unwrap();
            let parent = card.parent().expect("card in its section body");
            let bounds = card.compute_bounds(&parent).expect("laid out card");
            let left = bounds.x().round() as i32;
            let right = (parent.width() as f32 - bounds.x() - bounds.width()).round() as i32;
            (left, right)
        };
        let grouped = inner.cards.borrow()[0].1.clone();
        let ungrouped = inner.cards.borrow()[2].1.clone();
        assert!(grouped.has_css_class("grouped"));
        assert!(!ungrouped.has_css_class("grouped"));
        assert_eq!(margin("web"), (18, 8));
        assert_eq!(margin("lab"), (8, 8));
        window.destroy();
    }

    #[test]
    fn group_icon_update_requires_the_original_group() {
        let mut meta = Meta::default();
        meta.add_group("prod");
        meta.set_group_icon("prod", Some("server")).unwrap();
        let expected = meta.group("prod").unwrap().clone();

        let mut changed = meta.clone();
        changed.set_group_icon("prod", Some("database")).unwrap();
        let mut recolored = meta.clone();
        recolored.set_color("prod", Some("#88c0d0")).unwrap();
        let mut collapsed = meta.clone();
        collapsed.set_collapsed("prod", true);
        let mut removed = meta.clone();
        removed.remove_group("prod");
        let mut recreated = removed.clone();
        recreated.add_group("prod");
        let mut renamed = meta.clone();
        renamed.rename_group("prod", "production").unwrap();

        for mut stale in [changed, recolored, collapsed, removed, recreated, renamed] {
            let before = stale.clone();
            assert!(apply_group_icon(&mut stale, &expected, Some("folder")).is_err());
            assert_eq!(stale, before);
        }
        apply_group_icon(&mut meta, &expected, Some("folder")).unwrap();
        assert_eq!(meta.group("prod").unwrap().icon.as_deref(), Some("folder"));
        let expected = meta.group("prod").unwrap().clone();
        apply_group_icon(&mut meta, &expected, None).unwrap();
        assert_eq!(meta.group("prod").unwrap().icon, None);
    }

    // Signal dispatch regression, not an end-to-end pointer/GUI test.
    #[test]
    #[ignore = "requires a GTK display; run separately with --ignored --test-threads=1"]
    fn target_trace_does_not_consume_handlers() {
        gtk4::init().expect("GTK display");
        for (kind, payload) in [
            ("host", String::static_type()),
            ("group", GroupDrag::static_type()),
        ] {
            let target = gtk4::DropTarget::new(payload, gdk::DragAction::MOVE);
            trace_target(&target, kind);
            let entered = Rc::new(Cell::new(false));
            let flag = entered.clone();
            target.connect_enter(move |_, _, _| {
                flag.set(true);
                gdk::DragAction::MOVE
            });
            let moved = Rc::new(Cell::new(false));
            let flag = moved.clone();
            target.connect_motion(move |_, _, _| {
                flag.set(true);
                gdk::DragAction::MOVE
            });
            let dropped = Rc::new(Cell::new(false));
            let flag = dropped.clone();
            target.connect_drop(move |_, _, _, _| {
                flag.set(true);
                true
            });
            assert_eq!(
                target.emit_by_name::<gdk::DragAction>("enter", &[&0.0_f64, &0.0_f64]),
                gdk::DragAction::MOVE
            );
            assert!(entered.get(), "{kind} enter handler suppressed");
            assert_eq!(
                target.emit_by_name::<gdk::DragAction>("motion", &[&0.0_f64, &0.0_f64]),
                gdk::DragAction::MOVE
            );
            assert!(moved.get(), "{kind} motion handler suppressed");
            let value = if kind == "host" {
                "test".to_value()
            } else {
                GroupDrag("test".into()).to_value()
            };
            let value = glib::BoxedValue(value);
            assert!(target.emit_by_name::<bool>("drop", &[&value, &0.0_f64, &0.0_f64]));
            assert!(dropped.get(), "{kind} drop handler suppressed");
        }

        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let reordered = Rc::new(Cell::new(false));
        let flag = reordered.clone();
        accept_reorder(&card, move |name, after| {
            assert_eq!(name, "test");
            assert!(after);
            flag.set(true);
        });
        let target = card
            .observe_controllers()
            .item(0)
            .unwrap()
            .downcast::<gtk4::DropTarget>()
            .unwrap();
        target.emit_by_name::<gdk::DragAction>("motion", &[&0.0_f64, &1.0_f64]);
        assert!(card.has_css_class("drop-after"));
        let value = glib::BoxedValue("test".to_value());
        assert!(target.emit_by_name::<bool>("drop", &[&value, &0.0_f64, &1.0_f64]));
        assert!(reordered.get());
        assert!(!card.has_css_class("drop-before"));
        assert!(!card.has_css_class("drop-after"));
    }

    fn entry(name: &str, address: &str, group: Option<&str>) -> Entry {
        Entry {
            host: Host {
                name: name.into(),
                host: address.into(),
                group: group.map(String::from),
                ..Host::default()
            },
            editable: true,
            password: None,
            identity_passphrase: None,
        }
    }

    fn inventory() -> Inventory {
        let mut meta = Meta::default();
        meta.add_group("prod");
        meta.add_group("empty");
        Inventory {
            entries: vec![
                entry("web", "10.0.0.5", Some("prod")),
                entry("db", "10.0.0.6", Some("prod")),
                entry("lab", "lab.lan", None),
            ],
            meta,
            notes: Vec::new(),
        }
    }

    #[test]
    fn visible_navigation_follows_groups_and_expands_search_matches() {
        let mut inv = inventory();
        inv.entries
            .insert(0, entry("orphan", "orphan.lan", Some("gone")));
        let names = |inv: &Inventory, query: &str| -> Vec<String> {
            visible_entries(inv, query)
                .iter()
                .map(|e| e.host.name.clone())
                .collect()
        };
        assert_eq!(names(&inv, ""), ["web", "db", "orphan", "lab"]);
        inv.meta.set_collapsed("prod", true);
        assert_eq!(names(&inv, ""), ["orphan", "lab"]);
        assert_eq!(names(&inv, "prod"), ["web", "db"]);
        assert_eq!(names(&inv, "web"), ["web"]);
        assert!(names(&inv, "missing").is_empty());
    }

    #[test]
    fn navigation_initial_selection_and_boundaries_do_not_wrap() {
        assert_eq!(selection_index(None, 0, 1), None);
        assert_eq!(selection_index(None, 0, -1), None);
        assert_eq!(selection_index(None, 3, -1), Some(2));
        let mut selected = None;
        for expected in [0, 1, 2, 2, 2] {
            selected = selection_index(selected, 3, 1);
            assert_eq!(selected, Some(expected));
        }
        for expected in [1, 0, 0, 0] {
            selected = selection_index(selected, 3, -1);
            assert_eq!(selected, Some(expected));
        }
        assert_eq!(selection_index(None, 1, -1), Some(0));
    }

    #[test]
    fn quick_target_uses_visible_selection_then_first_then_typed_address() {
        let mut inv = inventory();
        assert_eq!(quick_target(&inv, "", Some("db")).unwrap().name, "db");
        assert_eq!(quick_target(&inv, "web", Some("db")).unwrap().name, "web");
        inv.meta.set_collapsed("prod", true);
        assert_eq!(quick_target(&inv, "", Some("db")).unwrap().name, "lab");
        assert_eq!(quick_target(&inv, " PROD ", Some("db")).unwrap().name, "db");
        let target = quick_target(&inv, "alice@new.example", Some("db")).unwrap();
        assert_eq!(target.host, "new.example");
        assert_eq!(target.user.as_deref(), Some("alice"));
        inv.entries.clear();
        assert!(quick_target(&inv, "", None).is_none());
        assert_eq!(
            quick_target(&inv, "new.example", None).unwrap().host,
            "new.example"
        );
    }

    #[test]
    fn navigation_accepts_only_plain_arrows_and_keypad_arrows() {
        for (key, direction) in [
            (gdk::Key::Up, -1),
            (gdk::Key::KP_Up, -1),
            (gdk::Key::Down, 1),
            (gdk::Key::KP_Down, 1),
        ] {
            assert_eq!(
                arrow_direction(key, gdk::ModifierType::empty()),
                Some(direction)
            );
            assert_eq!(
                arrow_direction(key, gdk::ModifierType::LOCK_MASK),
                Some(direction)
            );
            for modifier in [
                gdk::ModifierType::CONTROL_MASK,
                gdk::ModifierType::SHIFT_MASK,
                gdk::ModifierType::ALT_MASK,
                gdk::ModifierType::SUPER_MASK,
                gdk::ModifierType::META_MASK,
            ] {
                assert_eq!(arrow_direction(key, modifier), None);
            }
        }
        assert_eq!(
            arrow_direction(gdk::Key::Return, gdk::ModifierType::empty()),
            None
        );
    }

    #[test]
    #[ignore = "requires a GTK display; run separately with --ignored --test-threads=1"]
    fn navigation_retains_search_focus_flushes_debounce_and_focuses_cards() {
        gtk4::init().expect("GTK display");
        let panel = HostsPanel::new();
        let inner = &panel.inner;
        inner.state.borrow_mut().inventory = inventory();
        let window = gtk4::Window::new();
        window.set_default_size(360, 200);
        window.set_child(Some(&panel.widget));
        panel.widget.set_visible(true);
        window.present();
        rebuild(inner);
        inner.search.grab_focus();
        let focused = gtk4::prelude::GtkWindowExt::focus(&window);
        move_selection(inner, 1, false);
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("web"));
        move_selection(inner, 1, false);
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("db"));
        assert_eq!(gtk4::prelude::GtkWindowExt::focus(&window), focused);
        assert!(inner.selection_scroll_tick.borrow().is_some());
        let db_card = inner.cards.borrow()[1].1.clone();
        inner.search.emit_by_name::<()>("search-changed", &[]);
        assert_eq!(
            inner.cards.borrow()[1].1,
            db_card,
            "same query must not rebuild"
        );

        // Navigate before SearchEntry emits its delayed search-changed signal.
        inner.search.set_text("lab");
        move_selection(inner, 1, false);
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("lab"));
        assert_eq!(inner.cards.borrow().len(), 1);
        let lab_card = inner.cards.borrow()[0].1.clone();
        inner.search.emit_by_name::<()>("search-changed", &[]);
        assert_eq!(inner.cards.borrow()[0].1, lab_card);
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("lab"));
        inner.search.set_text(" LAB ");
        flush_search(inner);
        // set_text can emit an intermediate empty query while replacing the text.
        let trimmed_card = inner.cards.borrow()[0].1.clone();
        assert_eq!(*inner.rendered_query.borrow(), "LAB");
        flush_search(inner);
        inner.search.emit_by_name::<()>("search-changed", &[]);
        assert_eq!(
            inner.cards.borrow()[0].1,
            trimmed_card,
            "trimmed raw query is unchanged"
        );

        // No Ui is attached, so activation cannot start SSH or access credentials.
        assert!(ui(inner).is_none());
        inner.search.set_text("web");
        inner.search.emit_by_name::<()>("activate", &[]);
        assert_eq!(*inner.rendered_query.borrow(), "web");
        assert_eq!(inner.cards.borrow().len(), 1);
        assert!(inner.state.borrow().selected.is_none());

        inner.search.set_text("");
        flush_search(inner);
        select(inner, "web");
        move_selection(inner, 1, true);
        let destination = inner.cards.borrow()[1].1.clone();
        assert!(destination.is_focus());
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("db"));
        // Keyboard focus can enter a card without a preceding mouse selection.
        let focused_card = inner.cards.borrow()[0].1.clone();
        focused_card.grab_focus();
        let controllers = focused_card.observe_controllers();
        let keys = (0..controllers.n_items())
            .filter_map(|index| {
                controllers
                    .item(index)?
                    .downcast::<gtk4::EventControllerKey>()
                    .ok()
            })
            .next()
            .unwrap();
        assert!(keys.emit_by_name::<bool>(
            "key-pressed",
            &[&gdk::Key::KP_Down, &0_u32, &gdk::ModifierType::empty(),]
        ));
        assert!(destination.is_focus());
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("db"));

        inner.search.set_text("alice@new.example");
        flush_search(inner);
        assert!(inner.state.borrow().selected.is_none());
        assert!(inner.cards.borrow().is_empty());
        assert!(inner.selection_scroll_tick.borrow().is_none());
        move_selection(inner, -1, false);
        assert!(inner.state.borrow().selected.is_none());

        inner.search.set_text("Alice@new.example");
        flush_search(inner);
        let uppercase_card = inner.list.last_child().unwrap();
        let title = |card: &gtk4::Widget| {
            card.first_child()
                .unwrap()
                .first_child()
                .unwrap()
                .first_child()
                .unwrap()
                .downcast::<gtk4::Label>()
                .unwrap()
                .text()
                .to_string()
        };
        assert_eq!(title(&uppercase_card), "Connect to Alice@new.example");
        inner.search.set_text("alice@new.example");
        flush_search(inner);
        let lowercase_card = inner.list.last_child().unwrap();
        assert_ne!(uppercase_card, lowercase_card);
        assert_eq!(title(&lowercase_card), "Connect to alice@new.example");
        assert_eq!(*inner.rendered_query.borrow(), "alice@new.example");
        inner.search.emit_by_name::<()>("search-changed", &[]);
        assert_eq!(inner.list.last_child().unwrap(), lowercase_card);

        inner.search.set_text("");
        flush_search(inner);
        inner.dragging.set(true);
        inner.search.set_text("web");
        move_selection(inner, 1, false);
        flush_search(inner);
        assert!(inner.deferred_rebuild.get());
        assert_eq!(*inner.rendered_query.borrow(), "");
        inner.dragging.set(false);
        flush_search(inner);
        assert_eq!(*inner.rendered_query.borrow(), "web");
        move_selection(inner, 1, false);
        panel.widget.set_visible(false);
        assert!(inner.selection_scroll_tick.borrow().is_none());
        window.destroy();
    }

    #[test]
    #[ignore = "requires a GTK display; run separately with --ignored --test-threads=1"]
    fn navigation_reveals_after_layout_and_skips_collapsed_hosts() {
        gtk4::init().expect("GTK display");
        let panel = HostsPanel::new();
        let inner = &panel.inner;
        inner.state.borrow_mut().inventory = inventory();
        inner
            .state
            .borrow_mut()
            .inventory
            .meta
            .set_collapsed("prod", true);
        let window = gtk4::Window::new();
        window.set_default_size(360, 200);
        window.set_child(Some(&panel.widget));
        panel.widget.set_visible(true);
        window.present();
        rebuild(inner);
        assert_eq!(inner.cards.borrow().len(), 1);
        move_selection(inner, -1, false);
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("lab"));
        inner.search.set_text("prod");
        move_selection(inner, -1, false);
        assert_eq!(inner.cards.borrow().len(), 2);
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("db"));

        inner.search.set_text("");
        inner.state.borrow_mut().inventory = Inventory {
            entries: (0..60)
                .map(|index| entry(&format!("host-{index:02}"), "example.test", None))
                .collect(),
            ..Inventory::default()
        };
        rebuild(inner);
        // Several moves share one callback and invalidate the old scroll-restoring idle.
        for _ in 0..3 {
            move_selection(inner, -1, false);
        }
        assert_eq!(inner.state.borrow().selected.as_deref(), Some("host-57"));
        assert!(inner.selection_scroll_tick.borrow().is_some());
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while inner.selection_scroll_tick.borrow().is_some() && std::time::Instant::now() < deadline
        {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(inner.selection_scroll_tick.borrow().is_none());
        let adjustment = inner.scroll.vadjustment();
        assert!(adjustment.value() > 0.0);
        let bounds = inner.cards.borrow()[57]
            .1
            .compute_bounds(&inner.list)
            .unwrap();
        assert!(f64::from(bounds.y()) >= adjustment.value() - 1.0);
        assert!(
            f64::from(bounds.y() + bounds.height())
                <= adjustment.value() + adjustment.page_size() + 1.0
        );
        window.destroy();
    }

    #[test]
    fn layout_lists_groups_then_loose_hosts() {
        let inv = inventory();
        let sections = layout(&inv, "");
        let shape: Vec<(Option<&str>, usize)> = sections
            .iter()
            .map(|s| (s.group.map(|(_, g)| g.name.as_str()), s.entries.len()))
            .collect();
        assert_eq!(shape, [(Some("prod"), 2), (Some("empty"), 0), (None, 1)]);
    }

    #[test]
    fn searching_drops_empty_groups_and_matches_every_field() {
        let inv = inventory();
        let names = |q: &str| -> Vec<String> {
            layout(&inv, q)
                .iter()
                .flat_map(|s| s.entries.iter().map(|e| e.host.name.clone()))
                .collect()
        };
        assert_eq!(names("web"), ["web"]);
        assert_eq!(names("10.0.0"), ["web", "db"]);
        assert_eq!(names("prod"), ["web", "db"], "by group name");
        assert_eq!(names("lab.lan"), ["lab"]);
        assert!(names("zzz").is_empty());
        assert!(layout(&inv, "lab").iter().all(|s| s.group.is_none()));
    }

    #[test]
    fn a_host_in_an_unknown_group_is_listed_without_one() {
        let mut inv = inventory();
        inv.entries.push(entry("odd", "odd.lan", Some("gone")));
        let sections = layout(&inv, "");
        let loose = sections.last().unwrap();
        assert!(loose.group.is_none());
        assert!(loose.entries.iter().any(|e| e.host.name == "odd"));
    }

    #[test]
    fn group_titles_read_in_one_colour_on_every_group_colour() {
        let ink = luminance(parse_color(TITLE_INK).unwrap());
        for color in korterm_ssh::meta::AUTO_COLORS.iter().copied().chain([
            "#000000", "#ffffff", "#bf616a", "#4c566a", "#0000ff", "#ff0000",
        ]) {
            let background = header_background(parse_color(color).unwrap());
            let ratio = contrast(luminance(background), ink);
            assert!(ratio >= 4.5, "{color}: {ratio:.2}");
        }
        // A colour that already reads is left as it is; one that does not keeps its hue, lighter.
        assert_eq!(header_background([0xeb, 0xcb, 0x8b]), [0xeb, 0xcb, 0x8b]);
        let red = header_background([0xbf, 0x61, 0x6a]);
        assert!(red[0] > 0xbf && red[1] > 0x61 && red[0] > red[1], "{red:?}");
    }

    #[test]
    fn header_sequence_only_activates_short_independent_clicks() {
        let mut sequence = HeaderSequence::default();
        assert!(!sequence.release());
        sequence.press();
        assert!(sequence.release());
        assert!(!sequence.release());
        sequence.press();
        sequence.dragged = true;
        // Cancellation and drag-end must not reset suppression before a late release.
        assert!(!sequence.release());
        sequence.press();
        assert!(sequence.release());
        sequence.press();
        sequence.dragged = true;
        // GTK may consume the drag release entirely; the next press is independent.
        sequence.press();
        assert!(sequence.release());
    }

    #[test]
    fn context_menu_text_has_wcag_contrast_even_on_hover() {
        for surface in [[59, 66, 82], [80, 87, 101]] {
            for foreground in [[236, 239, 244], [255, 196, 202]] {
                assert!(contrast(luminance(surface), luminance(foreground)) >= 4.5);
            }
        }
    }

    #[test]
    fn autoscroll_only_moves_at_visible_edges() {
        assert_eq!(scroll_step(-1.0, 400.0), 0.0);
        assert_eq!(scroll_step(401.0, 400.0), 0.0);
        assert_eq!(scroll_step(10.0, 400.0), -12.0);
        assert_eq!(scroll_step(390.0, 400.0), 12.0);
        assert_eq!(scroll_step(200.0, 400.0), 0.0);
    }

    #[test]
    fn colour_css_is_per_group_position_with_readable_text() {
        let mut meta = Meta::default();
        meta.add_group("a");
        meta.add_group("b");
        meta.set_color("a", Some("#ffffff")).unwrap();
        meta.set_color("b", Some("#000000")).unwrap();
        let css = colors_css(&meta);
        assert!(css.contains(".host-card.grp-0 {"));
        assert!(css.contains(".group-head.grp-0 { background-color: rgb(255, 255, 255); }"));
        for class in ["group-title", "group-count", "group-chevron", "group-icon"] {
            assert!(css.contains(&format!(".group-head.grp-0 > .{class}")));
        }
        assert!(!css.contains("grp-0 label"));
        assert!(css.contains("color: #2e3440; }"));
        // Black cannot carry the dark title: its header is made lighter, the title stays the same.
        assert!(css.contains(".group-head.grp-1 { background-color: rgb("));
        assert!(!css.contains(".group-head.grp-1 { background-color: rgb(0, 0, 0); }"));
        assert_eq!(css.matches("color: #2e3440; }").count(), 2);
        assert!(css.contains("linear-gradient(rgba(0, 0, 0, 0.22), rgba(0, 0, 0, 0.22))"));
        assert!(css.contains(".host-card.grp-0:hover {"));
        assert!(css.contains("box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.55);"));
        assert!(css.contains(
            ".group-head.grp-0:hover { box-shadow: inset 0 0 0 2px rgba(46, 52, 64, 0.38); }"
        ));
    }

    #[test]
    fn a_file_manager_command_is_split_without_a_shell_and_gets_the_address_last() {
        // Not a program, not a command line that parses, nothing at all.
        assert!(launch_program("", "sftp://h/").is_err());
        assert!(launch_program("'unterminated", "sftp://h/").is_err());
        assert!(launch_program("/nonexistent/korterm-fm --new-window", "sftp://h/").is_err());
        // A program with an option and a quoted argument; `true` ignores them all.
        assert!(launch_program("true --new-window 'a b'", "sftp://h/").is_ok());
        // `$(…)` and `;` are text for the program, never run: the program here does not exist.
        assert!(launch_program("/nonexistent/$(touch /tmp/korterm-pwn);x", "sftp://h/").is_err());
        assert!(!std::path::Path::new("/tmp/korterm-pwn").exists());
    }

    #[test]
    fn jumps_are_followed_by_host_name() {
        let host = |jump: &str| Host {
            host: "h".into(),
            jump: Some(jump.into()),
            ..Host::default()
        };
        assert!(jumps_through(&host("gate"), "gate"));
        assert!(jumps_through(&host("a,me@gate:2222"), "gate"));
        assert!(!jumps_through(&host("gate2"), "gate"));
        assert!(!jumps_through(&Host::default(), "gate"));
    }

    #[test]
    fn names_are_listed_briefly() {
        assert_eq!(name_list(["a", "b"]), "a, b");
        assert_eq!(
            name_list(["a", "b", "c", "d", "e", "f", "g", "h"]),
            "a, b, c, d, e, f and 2 more"
        );
    }

    #[test]
    fn panel_keeps_builtin_nord_surfaces_without_the_own_colors_class() {
        assert!(!STYLE.contains("window.korterm-own-colors"));
        assert!(!STYLE.contains("rgba(236, 239, 244,"));
        assert!(STYLE.contains(".hosts-panel { background-color: #3b4252; }"));
        assert!(
            STYLE.contains(".hosts-panel .host-card:not(.grouped) { background-color: #434c5e;")
        );
    }

    #[test]
    fn card_text_shows_the_jump() {
        let host = Host {
            host: "h".into(),
            user: Some("u".into()),
            port: Some(2200),
            jump: Some("b".into()),
            ..Host::default()
        };
        assert_eq!(card_text(&host), "u@h:2200  ↪ b");
    }
}
