//! The quick commands bar: a thin row under the terminal with buttons for visible commands of
//! `quick-commands.yaml`. A click types the command into the focused pane (and runs it when its
//! text ends with a line break). The first button lists every command, with a search; a right
//! click adds, edits, moves and deletes them. The file is watched, so every window shows a change
//! at once.
//!
//! The list also opens on its own shortcut (`quick-commands-list`, F2 by default), at the bottom
//! of the terminal column even while the bar itself is hidden.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib, pango};
use korterm_quick::{Command, CommandDestination, CommandLocation, Commands, Item, Send};

use crate::hosts_panel::{danger, fill_menu, item, popup_menu, popup_menu_then, MenuItem};
use crate::i18n::{is_russian, text};
use crate::quick_dialogs::{self, CommandForm};
use crate::tabler_icons;
use crate::Ui;

/// How long to wait after a change of the file before reading it: an editor's save is often
/// several events.
const RELOAD_DELAY: Duration = Duration::from_millis(250);
/// Longest label of a button, in characters; the tooltip has the rest.
const LABEL_CHARS: i32 = 24;
/// Lines of a command shown in its tooltip and in the list.
const PREVIEW_LINES: usize = 3;
const AUTOSCROLL_EDGE: f64 = 40.0;
const AUTOSCROLL_STEP: f64 = 12.0;
const AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(30);

static NEXT_DRAG_TOKEN: AtomicU64 = AtomicU64::new(1);

const STYLE: &str = r#"
/* Nord's second polar night, as the SSH panel. */
.quick-bar {
    background-color: #343b49;
    color: #d8dee9;
    padding: 3px 8px;
    /* A rounded floating bar like the tab strip: the corners and the margin show the terminal's
       background (the column behind it is painted in that colour, see `lib.rs`). */
    margin: 2px 6px 4px 6px;
    border-radius: 10px;
}
/* No element qualifier (not just "button."): a group's button is a GtkMenuButton, whose own
   CSS node is named "menubutton", not "button" (that name is its *inner* toggle node instead) —
   a selector that required "button" would silently never match it. */
.quick-bar .quick-list-button,
.quick-bar .quick-command {
    background-image: none;
    background-color: #3b4252;
    color: #d8dee9;
    box-shadow: none;
}
.quick-bar .quick-list-button image,
.quick-bar .quick-command image,
.quick-bar .quick-list-button label,
.quick-bar .quick-command label {
    color: inherit;
}
/* A command of a group's popover: one chip style, with the same surface, outline and radius as
   the cards of the SSH panel and the buttons of the header. */
.quick-bar .quick-command:not(.quick-bar-button) {
    min-height: 22px;
    padding: 1px 8px;
    margin: 0 2px;
    border: 1px solid #4c566a;
    border-radius: 8px;
    font-size: 0.9em;
}
/* The buttons on the bar itself (the list button, a command, a group) are made like a terminal
   tab (`session-tab-group` in chrome.rs): a 1 px outline of the same colour, a line of text of
   the tab's size and the same explicit content height, independent of GTK theme padding.
   `sync_tab_height` adds the height of a larger interface scale. */
.quick-bar .quick-bar-button {
    min-height: 28px;
    padding: 0 8px;
    border: 1px solid #68758a;
    border-radius: 8px;
    font-size: 0.85em;
}
.quick-bar .quick-command.quick-bar-button {
    margin: 0 2px;
}
.quick-bar .quick-list-button:hover,
.quick-bar .quick-command:hover {
    background-image: none;
    background-color: #434c5e;
    border-color: #5b6780;
    color: #eceff4;
}
.quick-bar .quick-drop-before-horizontal {
    box-shadow: inset 3px 0 #88c0d0;
}
.quick-bar .quick-drop-after-horizontal {
    box-shadow: inset -3px 0 #88c0d0;
}
.quick-bar .quick-drop-end.quick-drop-after-horizontal {
    box-shadow: inset 3px 0 #88c0d0;
}
.quick-drop-before-vertical {
    box-shadow: inset 0 3px #88c0d0;
}
.quick-drop-after-vertical {
    box-shadow: inset 0 -3px #88c0d0;
}
.quick-drop-into {
    box-shadow: inset 0 0 0 2px #88c0d0;
}
/* A MenuButton has an inner toggle button; keep only the outer quick-command surface and
   prevent dark desktop GTK themes from bleeding text or button fills into light schemes. */
.quick-bar .quick-group > button,
.quick-bar .quick-group > button:hover,
.quick-bar .quick-group > button:active,
.quick-bar .quick-group > button:checked,
.quick-bar .quick-group > button:backdrop {
    min-height: 28px;
    padding-top: 0;
    padding-bottom: 0;
    background: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    border-radius: inherit;
    color: inherit;
}
.quick-bar .quick-group > button label,
.quick-bar .quick-group > button image,
.quick-bar .quick-group > button arrow {
    color: inherit;
}
.quick-bar .quick-command.quick-group {
    color: #fdfdfd;
    font-weight: 600;
}
/* Override the normal group surface only while its center accepts a command. */
.quick-bar .quick-command.quick-group.quick-drop-into {
    border-color: #88c0d0;
    background-color: #526b7a;
    box-shadow: inset 0 0 0 2px #88c0d0;
    color: #fbfce1;
}
.quick-bar .quick-hint {
    color: #c5ccd9;
    font-size: 0.9em;
    margin: 0 8px;
}
.quick-bar .quick-error {
    color: #bf616a;
    font-size: 0.9em;
    margin: 0 8px;
}
/* A menu belongs to the widget tree of the bar and follows its built-in palette, including
   its surface and pointer. Labels inherit so group chips keep their own text colours. */
.quick-bar popover:not(.quick-preview-popup):not(.header-action-preview) {
    color: #d8dee9;
}
.quick-bar popover:not(.quick-preview-popup):not(.header-action-preview) > contents {
    background-image: none;
    background-color: #3b4252;
    color: #d8dee9;
    border: 1px solid #4c566a;
}
.quick-bar popover:not(.quick-preview-popup):not(.header-action-preview) > arrow {
    background-image: none;
    background-color: #3b4252;
    border-color: #4c566a;
    box-shadow: none;
}
.quick-bar popover:not(.quick-preview-popup):not(.header-action-preview) label {
    color: inherit;
}
.quick-bar popover:not(.quick-preview-popup):not(.header-action-preview) .menu-danger label {
    color: #bf616a;
}
.quick-bar popover:not(.quick-preview-popup):not(.header-action-preview) .quick-preview {
    color: #c5ccd9;
    font-family: monospace;
    font-size: 0.85em;
}
/* The all-commands popover is parented to the terminal area, outside `.quick-bar`. Paint its
   surface, pointer and child widgets too: Ubuntu's GTK theme otherwise leaves a white popover,
   search field and list inside the dark palette. It follows the bar's built-in palette in both
   `interface-colors` modes. */
popover.quick-all-popover {
    color: #d8dee9;
}
popover.quick-all-popover > contents {
    background-image: none;
    background-color: #3b4252;
    color: #d8dee9;
    border: 1px solid #4c566a;
}
popover.quick-all-popover > arrow {
    background-image: none;
    background-color: #3b4252;
    border-color: #4c566a;
    box-shadow: none;
}
popover.quick-all-popover entry,
popover.quick-all-popover list,
popover.quick-all-popover list row,
popover.quick-all-popover button {
    background-image: none;
    background-color: transparent;
    color: #d8dee9;
}
popover.quick-all-popover entry {
    background-color: #2e3440;
    border: 1px solid #4c566a;
}
popover.quick-all-popover entry:focus-within {
    border-color: #88c0d0;
}
popover.quick-all-popover entry text,
popover.quick-all-popover entry image,
popover.quick-all-popover button label,
popover.quick-all-popover button image {
    color: inherit;
}
popover.quick-all-popover button:hover {
    background-color: #434c5e;
    color: #eceff4;
}
/* A border between rows, including the all-commands popover parented to the terminal area. */
.quick-bar popover list row,
.quick-all-list row {
    border-bottom: 1px solid alpha(#d8dee9, 0.1);
}
.quick-bar popover list row:last-child,
.quick-all-list row:last-child {
    border-bottom: none;
}
/* Rows of the list take their own text and surface colours: the GTK theme's hover and selected
   rows may bring dark text, and the labels must not keep it. */
.quick-all-list row {
    color: #d8dee9;
}
.quick-all-list row label {
    color: inherit;
}
.quick-all-list row:hover {
    background-color: #434c5e;
}
.quick-all-list row:selected,
.quick-all-list row:selected:hover {
    background-color: #4c566a;
    color: #eceff4;
}
/* The bar keeps these built-in surfaces in both `interface-colors` modes: this module is
   recoloured from the terminal scheme, not from the desktop GTK theme. */
.quick-bar { background-color: #3b4252; color: #fdfdfd; }
.quick-bar .quick-hint { color: #fbfce0; }
.quick-bar .quick-error { color: #fbfcdf; }
.quick-bar .quick-list-button,
.quick-bar .quick-command { background-color: #434c5e; color: #fdfdfd; }
.quick-bar .quick-list-button:backdrop,
.quick-bar .quick-command:backdrop,
.quick-bar .quick-command.quick-group:backdrop { color: #fdfdfd; }
.quick-bar .quick-list-button:hover,
.quick-bar .quick-command:hover,
.quick-bar .quick-command.quick-group:hover { background-color: #4c566a; color: #fdfdfd; }
.quick-bar .quick-list-button:checked,
.quick-bar .quick-command:checked,
.quick-bar .quick-command.quick-group:checked { background-color: #556076; color: #fbfdff; }
.quick-bar .quick-command.quick-group.quick-drop-into { background-color: #526b7a; color: #fbfce1; }
"#;

fn install_style() {
    crate::chrome_theme::register_terminal(STYLE);
}

#[derive(Clone)]
enum DraggedItem {
    Command {
        location: CommandLocation,
        command: Command,
    },
    Group {
        name: String,
    },
}

#[derive(Clone)]
struct ActiveDrag {
    token: String,
    item: DraggedItem,
    queued: bool,
    owner: Option<glib::WeakRef<gtk4::Popover>>,
    source: Option<glib::WeakRef<gtk4::DragSource>>,
}

#[derive(Clone)]
enum TopLevelAnchor {
    Command {
        location: CommandLocation,
        command: Command,
    },
    Group {
        name: String,
    },
}

#[derive(Clone)]
enum DropDestination {
    Item(TopLevelAnchor),
    End,
}

#[derive(Clone)]
enum GroupDropDestination {
    End {
        name: String,
    },
    Item {
        name: String,
        location: CommandLocation,
        command: Command,
    },
}

struct CachedListRow {
    row: gtk4::ListBoxRow,
    location: CommandLocation,
    command: Command,
    name_lower: String,
    text_lower: String,
    matches: Cell<bool>,
}

fn normalized_query(query: &str) -> String {
    query.trim().to_lowercase()
}

fn indexed_match(name: &str, text: &str, query: &str) -> bool {
    query.is_empty() || name.contains(query) || text.contains(query)
}

struct Inner {
    widget: gtk4::Box,
    /// The first button of the bar, which anchors the list whenever the bar is shown.
    list_button: gtk4::Button,
    /// The buttons of the commands, or a hint or an error in their place.
    buttons: gtk4::Box,
    scroll: gtk4::ScrolledWindow,
    /// The list behind the first button.
    search: gtk4::SearchEntry,
    list: gtk4::ListBox,
    list_scroll: gtk4::ScrolledWindow,
    selection_scroll_tick: RefCell<Option<gtk4::TickCallbackId>>,
    list_popover: gtk4::Popover,
    /// Visible matches, in display order, for Enter in the search field.
    listed: RefCell<Vec<CommandLocation>>,
    /// Stable container indices, including filtered-out rows, for row activation and DnD.
    list_rows: RefCell<Vec<CachedListRow>>,
    list_dirty: Cell<bool>,
    /// Rows of the current model already in the list while it is being built a slice at a time
    /// (`build_list_rows`), and that model, or `None` once the list is complete.
    built: Cell<usize>,
    built_model: RefCell<Option<Commands>>,
    /// How many rows of the list were measured ahead of its first opening (`prewarm_list`).
    warmed: Cell<usize>,
    list_query: RefCell<Option<String>>,
    list_empty: gtk4::Label,
    path: RefCell<Option<PathBuf>>,
    commands: RefCell<Commands>,
    ui: RefCell<Weak<Ui>>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
    reload_pending: Cell<bool>,
    refresh_needed: Cell<bool>,
    list_needed: Cell<bool>,
    rendered: Cell<bool>,
    popovers: RefCell<Vec<glib::WeakRef<gtk4::Popover>>>,
    suppress_activation: Cell<bool>,
    activation_epoch: Cell<u64>,
    active_drag: RefCell<Option<ActiveDrag>>,
    autoscroll_timer: RefCell<Option<glib::SourceId>>,
    autoscroll_direction: Cell<i8>,
    autoscroll_position: Cell<Option<(f64, f64)>>,
    /// Whether the plugin is on.
    enabled: Cell<bool>,
    /// Whether the user hid the bar with its key or menu item.
    hidden: Cell<bool>,
}

#[derive(Clone)]
pub struct QuickBar {
    pub widget: gtk4::Box,
    inner: Rc<Inner>,
}

/// A handler that does nothing once the bar is gone.
fn bind(inner: &Rc<Inner>, f: impl Fn(&Rc<Inner>) + 'static) -> Rc<dyn Fn()> {
    let weak = Rc::downgrade(inner);
    Rc::new(move || {
        if let Some(inner) = weak.upgrade() {
            f(&inner);
        }
    })
}

impl QuickBar {
    /// The bar starts hidden and empty; `attach` fills it.
    pub fn new() -> Self {
        install_style();
        let widget = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
        widget.add_css_class("quick-bar");
        widget.set_visible(false);

        // The list is parented to the terminal column instead of this button so its shortcut
        // works even while the bar is hidden.
        let all = tabler_icons::named_button("korkit-tabler-list-symbolic");
        all.add_css_class("flat");
        all.add_css_class("quick-list-button");
        all.add_css_class("quick-bar-button");
        // The button shows an icon only. An empty line of text next to it keeps the button as
        // high as a tab's title on a display whose fonts are taller than the theme's smallest
        // button; it has no width.
        let image = all.child();
        all.set_child(None::<&gtk4::Widget>);
        let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        if let Some(image) = image {
            line.append(&image);
        }
        line.append(&gtk4::Label::new(None));
        all.set_child(Some(&line));
        crate::chrome::set_tooltip_top(&all, text("All quick commands", "Все быстрые команды"));
        all.set_focus_on_click(false);
        widget.append(&all);

        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        buttons.set_valign(gtk4::Align::Center);
        let scroll = gtk4::ScrolledWindow::new();
        // No scrollbar: the wheel scrolls the row, and the list has every command anyway.
        scroll.set_policy(gtk4::PolicyType::External, gtk4::PolicyType::Never);
        scroll.set_hexpand(true);
        scroll.set_propagate_natural_height(true);
        scroll.set_child(Some(&buttons));
        widget.append(&scroll);

        let search = gtk4::SearchEntry::new();
        search.set_placeholder_text(Some(text("Search commands", "Поиск команд")));
        let list = gtk4::ListBox::new();
        list.add_css_class("quick-all-list");
        list.set_selection_mode(gtk4::SelectionMode::Browse);
        list.set_activate_on_single_click(false);
        let list_empty = gtk4::Label::new(Some(text(
            "No quick commands yet",
            "Быстрых команд пока нет",
        )));
        list_empty.add_css_class("dim-label");
        list_empty.set_margin_top(8);
        list_empty.set_margin_bottom(8);
        list.set_placeholder(Some(&list_empty));
        let list_scroll = gtk4::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(420)
            .width_request(LIST_WIDTH)
            .build();
        let add = gtk4::Button::new();
        add.add_css_class("flat");
        {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            row.append(&tabler_icons::named_image("korkit-tabler-plus-symbolic"));
            row.append(&gtk4::Label::new(Some(text(
                "Add command…",
                "Добавить команду…",
            ))));
            add.set_child(Some(&row));
        }
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        content.set_margin_top(4);
        content.set_margin_bottom(4);
        content.set_margin_start(4);
        content.set_margin_end(4);
        let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        search.set_hexpand(true);
        header.append(&search);
        let (size_button, size_controls) = list_size_controls(&list_scroll);
        header.append(&size_button);
        content.append(&header);
        content.append(&size_controls);
        content.append(&list_scroll);
        content.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        content.append(&add);
        let list_popover = gtk4::Popover::new();
        list_popover.set_autohide(true);
        list_popover.set_position(gtk4::PositionType::Top);
        list_popover.set_halign(gtk4::Align::Start);
        list_popover.add_css_class("quick-all-popover");
        list_popover.set_child(Some(&content));

        let inner = Rc::new(Inner {
            widget: widget.clone(),
            list_button: all.clone(),
            buttons,
            scroll: scroll.clone(),
            search: search.clone(),
            list: list.clone(),
            list_scroll: list_scroll.clone(),
            selection_scroll_tick: RefCell::new(None),
            list_popover: list_popover.clone(),
            listed: RefCell::new(Vec::new()),
            list_rows: RefCell::new(Vec::new()),
            list_dirty: Cell::new(true),
            built: Cell::new(0),
            built_model: RefCell::new(None),
            warmed: Cell::new(0),
            list_query: RefCell::new(None),
            list_empty,
            path: RefCell::new(None),
            commands: RefCell::new(Commands::default()),
            ui: RefCell::new(Weak::new()),
            monitors: RefCell::new(Vec::new()),
            reload_pending: Cell::new(false),
            refresh_needed: Cell::new(false),
            list_needed: Cell::new(false),
            rendered: Cell::new(false),
            popovers: RefCell::new(Vec::new()),
            suppress_activation: Cell::new(false),
            activation_epoch: Cell::new(0),
            active_drag: RefCell::new(None),
            autoscroll_timer: RefCell::new(None),
            autoscroll_direction: Cell::new(0),
            autoscroll_position: Cell::new(None),
            enabled: Cell::new(false),
            hidden: Cell::new(false),
        });

        {
            let weak = Rc::downgrade(&inner);
            list.set_filter_func(move |row| {
                weak.upgrade().is_some_and(|inner| {
                    usize::try_from(row.index())
                        .ok()
                        .and_then(|index| {
                            inner
                                .list_rows
                                .borrow()
                                .get(index)
                                .map(|entry| entry.matches.get())
                        })
                        .unwrap_or(false)
                })
            });
        }
        install_bar_scroll(&inner);
        sync_tab_height(&inner);

        {
            let weak = Rc::downgrade(&inner);
            all.connect_clicked(move |_| {
                trace("clicked all-list", None);
                if let Some(inner) = weak.upgrade() {
                    open_list(&inner);
                }
            });
        }
        {
            let run = bind(&inner, fill_list);
            search.connect_search_changed(move |_| run());
        }
        {
            // Enter in the search activates the current keyboard selection.
            let weak = Rc::downgrade(&inner);
            search.connect_activate(move |_| {
                if let Some(inner) = weak.upgrade() {
                    // SearchEntry debounces search-changed; Enter must use the current text.
                    fill_list(&inner);
                    if let Some((location, expected)) = selected_list_command(&inner) {
                        activate_expected_command(
                            &inner,
                            location,
                            &expected,
                            Send::AsWritten,
                            Some(&inner.list_popover),
                        );
                    }
                }
            });
        }
        {
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = Rc::downgrade(&inner);
            keys.connect_key_pressed(move |_, key, _, modifiers| {
                if modifiers.intersects(
                    gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK
                        | gdk::ModifierType::META_MASK
                        | gdk::ModifierType::SHIFT_MASK,
                ) {
                    return glib::Propagation::Proceed;
                }
                let direction = match key {
                    gdk::Key::Down | gdk::Key::KP_Down => 1,
                    gdk::Key::Up | gdk::Key::KP_Up => -1,
                    _ => return glib::Propagation::Proceed,
                };
                if let Some(inner) = weak.upgrade() {
                    move_list_selection(&inner, direction);
                }
                glib::Propagation::Stop
            });
            search.add_controller(keys);
        }
        {
            let weak = Rc::downgrade(&inner);
            list.connect_row_activated(move |_, row| {
                trace("row-activated", None);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let entry = cached_row_command(&inner, row.index());
                if let Some((location, expected)) = entry {
                    activate_expected_command(
                        &inner,
                        location,
                        &expected,
                        Send::AsWritten,
                        Some(&inner.list_popover),
                    );
                }
            });
        }
        {
            let weak = Rc::downgrade(&inner);
            add.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.list_popover.popdown();
                    new_command(&inner);
                }
            });
        }
        {
            let weak = Rc::downgrade(&inner);
            list_popover.connect_map(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.search.grab_focus();
                }
            });
        }
        {
            let weak = Rc::downgrade(&inner);
            list_popover.connect_closed(move |_| {
                if let Some(inner) = weak.upgrade() {
                    if let Some(content) = inner.list_popover.child() {
                        close_list_context_menus(&content);
                    }
                    let tick = inner.selection_scroll_tick.borrow_mut().take();
                    if let Some(tick) = tick {
                        tick.remove();
                    }
                    give_back_focus(&inner);
                }
            });
        }
        {
            // The popover has its own surface, so its shortcut may not reach the window. Catch
            // Escape here too, before SearchEntry handles it by clearing the query.
            let weak = Rc::downgrade(&inner);
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            keys.connect_key_pressed(move |_, key, keycode, state| {
                let Some(inner) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if key == gdk::Key::Escape {
                    if inner
                        .list_popover
                        .child()
                        .is_some_and(|content| close_list_context_menus(&content))
                    {
                        return glib::Propagation::Stop;
                    }
                    inner.list_popover.popdown();
                    return glib::Propagation::Stop;
                }
                if ui(&inner).is_some_and(|ui| {
                    let latin = crate::input::latin_keyval(&ui.area.display(), keycode, key, state);
                    ui.terminal.borrow().bindings.lookup(latin, state)
                        == Some(crate::shortcut::Action::QuickCommandsList)
                }) {
                    inner.list_popover.popdown();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            list_popover.add_controller(keys);
        }

        // The list owns the grab. A click inside the list dismisses a nested menu, while a click
        // on the menu's own surface reaches its action and a click outside both surfaces falls
        // through to the list's autohide grab (including X11 grabs routed to the list surface).
        let clicks = gtk4::EventControllerLegacy::new();
        clicks.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let popup = list_popover.downgrade();
        clicks.connect_event(move |_, event| {
            if matches!(
                event.event_type(),
                gdk::EventType::ButtonPress | gdk::EventType::TouchBegin
            ) {
                if let Some(popup) = popup.upgrade() {
                    let inside_list = event
                        .surface()
                        .is_some_and(|surface| Some(surface) == popup.surface())
                        && event.position().is_some_and(|(x, y)| {
                            let (shift_x, shift_y) = popup.surface_transform();
                            popup.contains(x - shift_x, y - shift_y)
                        });
                    if inside_list {
                        if let Some(content) = popup.child() {
                            if close_list_context_menus(&content) {
                                return glib::Propagation::Stop;
                            }
                        }
                    }
                }
            }
            glib::Propagation::Proceed
        });
        list_popover.add_controller(clicks);

        // A right click on the bar itself (not on a command) offers to add one.
        let right = gtk4::GestureClick::new();
        right.set_button(gdk::BUTTON_SECONDARY);
        {
            let weak = Rc::downgrade(&inner);
            right.connect_pressed(move |_, _, x, y| {
                if let Some(inner) = weak.upgrade() {
                    let items = vec![
                        item(
                            text("Add command…", "Добавить команду…"),
                            "korkit-tabler-plus-symbolic",
                            bind(&inner, new_command),
                        ),
                        item(
                            text("New group…", "Новая группа…"),
                            "korkit-tabler-folder-plus-symbolic",
                            bind(&inner, new_group),
                        ),
                    ];
                    popup_menu(&inner.widget, x, y, items);
                }
            });
        }
        widget.add_controller(right);

        reset_activation_on_input(&inner, &widget);
        accept_viewport_drop(&inner);
        observe_popover(&inner, &list_popover);
        Self { widget, inner }
    }

    /// Connects the bar to its window and starts reading the file.
    pub fn attach(&self, ui: Weak<Ui>, column: &gtk4::Box) {
        *self.inner.ui.borrow_mut() = ui;
        let inner = &self.inner;
        inner.list_popover.set_parent(column);
        if let Some(window) = inner.ui.borrow().upgrade() {
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = Rc::downgrade(inner);
            keys.connect_key_pressed(move |_, key, _, _| {
                if weak
                    .upgrade()
                    .is_some_and(|inner| cancel_drag_on_escape(&inner, key))
                {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            window.window.add_controller(keys);
        }
        match crate::settings::config_dir() {
            Some(dir) => {
                let path = korterm_quick::default_path(&dir);
                if let Err(err) = korterm_quick::seed_defaults(&path, is_russian()) {
                    eprintln!("korterm: cannot seed default quick commands: {err}");
                }
                watch(inner, &path);
                *inner.path.borrow_mut() = Some(path);
                let weak = Rc::downgrade(inner);
                glib::idle_add_local_once(move || {
                    if let Some(inner) = weak.upgrade() {
                        reload(&inner);
                    }
                });
            }
            None => show_error(
                inner,
                text(
                    "There is no configuration directory.",
                    "Каталог конфигурации недоступен.",
                ),
            ),
        }
    }

    /// Sets the initial state of a new window before the plugin is enabled.
    pub fn set_initially_visible(&self, visible: bool) {
        self.inner.hidden.set(!visible);
        self.update_visibility();
    }

    /// Makes the bar available or not, as the plugin's switch says.
    pub fn set_enabled(&self, on: bool) {
        self.inner.enabled.set(on);
        self.update_visibility();
    }

    /// Shows or hides the bar, as its key and menu item do.
    pub fn toggle(&self) {
        let hidden = !self.inner.hidden.get();
        self.inner.hidden.set(hidden);
        self.update_visibility();
    }

    /// Fits the height of the bar's buttons to the terminal tabs again, for the interface text
    /// scale that is in force now. The window calls it after the scale has changed.
    pub fn sync_tab_height(&self) {
        sync_tab_height(&self.inner);
    }

    /// Opens the list of every command, as its own shortcut does; works whether or not the bar
    /// is shown.
    pub fn open_list(&self) {
        open_list(&self.inner);
    }

    /// Opens the normal editor with a command proposed by the assistant.
    /// The user must review the name and text before saving.
    pub fn add_from_assistant(&self, command: &str, suggested_name: &str) {
        let name = suggested_name.trim();
        let name = if name.is_empty() {
            "Assistant command"
        } else {
            name
        };
        open_editor(
            &self.inner,
            None,
            Command {
                name: name.chars().take(korterm_quick::NAME_MAX).collect(),
                text: command.to_owned(),
                ..Command::default()
            },
        );
    }

    /// Saves an assistant command without opening the editor.
    /// The caller must only use this for an explicit user-requested automation.
    pub fn save_from_assistant(&self, command: &str, suggested_name: &str) -> Result<(), String> {
        let path =
            path(&self.inner).ok_or_else(|| "quick commands path is unavailable".to_string())?;
        let mut list = Commands::load(&path).map_err(|error| error.to_string())?;
        let name = suggested_name.trim();
        let name = if name.is_empty() {
            "Assistant command"
        } else {
            name
        };
        let command = Command {
            name: name.chars().take(korterm_quick::NAME_MAX).collect(),
            text: command.to_owned(),
            ..Command::default()
        };
        list.insert_command(CommandDestination::Bar(list.items.len()), command)
            .map_err(|error| error.to_string())?;
        list.save(&path).map_err(|error| error.to_string())?;
        reload(&self.inner);
        Ok(())
    }

    /// Used by the window focus guard; includes group popovers and an actual GDK drag.
    pub fn interaction_active(&self) -> bool {
        interaction_active(&self.inner)
    }

    fn update_visibility(&self) {
        let shown = self.inner.enabled.get() && !self.inner.hidden.get();
        if !shown {
            stop_autoscroll(&self.inner);
        }
        self.widget.set_visible(shown);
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
    trace("reload-scheduled", None);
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

fn path(inner: &Rc<Inner>) -> Option<PathBuf> {
    inner.path.borrow().clone()
}

fn ui(inner: &Rc<Inner>) -> Option<Rc<Ui>> {
    inner.ui.borrow().upgrade()
}

fn parent_window(inner: &Rc<Inner>) -> Option<gtk4::Window> {
    ui(inner).map(|ui| ui.window.clone().upcast())
}

/// The terminal's cursor stops blinking while the list covers it (as it already does for the
/// terminal's own context menu, `pointer.rs`), and the keyboard goes back to it once closed.
fn interaction_active(inner: &Inner) -> bool {
    inner.active_drag.borrow().is_some()
        || inner
            .popovers
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .any(|p| p.is_visible())
}

fn give_back_focus(inner: &Rc<Inner>) {
    let weak = Rc::downgrade(inner);
    glib::idle_add_local_once(move || {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        if interaction_active(&inner) {
            return;
        }
        if let Some(ui) = ui(&inner) {
            ui.terminal.borrow_mut().popup_open = false;
            if !ui.window.is_active() {
                return;
            }
            // Never take focus from another editor, popover, or confirmation dialog.
            if gtk4::prelude::GtkWindowExt::focus(&ui.window).is_none_or(|focus| {
                focus == ui.area.clone().upcast::<gtk4::Widget>()
                    || focus.is_ancestor(&inner.widget)
                    || focus.is_ancestor(&inner.list_popover)
            }) {
                ui.restore_terminal_focus_if_allowed();
            }
        }
    });
}

fn list_size_controls(scroll: &gtk4::ScrolledWindow) -> (gtk4::Button, gtk4::Box) {
    let button = tabler_icons::named_button("korkit-tabler-grip-horizontal-symbolic");
    let label = text("Resize command list", "Изменить размер списка команд");
    button.add_css_class("flat");
    button.set_size_request(28, 28);
    crate::chrome::set_tooltip(&button, label);
    button.update_property(&[gtk4::accessible::Property::Label(label)]);

    let controls = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    controls.set_visible(false);
    let dimensions = gtk4::Grid::builder()
        .row_spacing(4)
        .column_spacing(6)
        .build();
    let width = gtk4::SpinButton::with_range(280.0, 900.0, 20.0);
    let height = gtk4::SpinButton::with_range(80.0, 720.0, 20.0);
    for (row, (caption, field)) in [
        (text("Width", "Ширина"), &width),
        (text("Height", "Высота"), &height),
    ]
    .into_iter()
    .enumerate()
    {
        let label = gtk4::Label::new(Some(caption));
        label.set_mnemonic_widget(Some(field));
        label.set_xalign(0.0);
        dimensions.attach(&label, 0, row as i32, 1, 1);
        dimensions.attach(field, 1, row as i32, 1, 1);
    }
    controls.append(&dimensions);
    let apply = gtk4::Button::with_label(text("Apply", "Применить"));
    apply.set_halign(gtk4::Align::End);
    controls.append(&apply);

    {
        let (controls, scroll, width, height) = (
            controls.clone(),
            scroll.clone(),
            width.clone(),
            height.clone(),
        );
        button.connect_clicked(move |_| {
            let show = !controls.is_visible();
            if show {
                let (max_width, max_height) = scroll
                    .root()
                    .and_then(|root| root.downcast::<gtk4::Window>().ok())
                    .map_or((900, 720), |window| {
                        (
                            (window.width() - 32).max(280),
                            (window.height() - 100).max(80),
                        )
                    });
                width.set_range(280.0, f64::from(max_width));
                height.set_range(80.0, f64::from(max_height));
                width.set_value(f64::from(scroll.width()));
                height.set_value(f64::from(scroll.height()));
            }
            controls.set_visible(show);
            if show {
                width.grab_focus();
            }
        });
    }
    {
        let scroll = scroll.clone();
        let controls = controls.downgrade();
        let button = button.downgrade();
        apply.connect_clicked(move |_| {
            width.update();
            height.update();
            scroll.set_propagate_natural_height(false);
            scroll.set_max_content_height(-1);
            scroll.set_width_request(width.value_as_int());
            scroll.set_min_content_height(height.value_as_int());
            if let Some(controls) = controls.upgrade() {
                controls.set_visible(false);
            }
            if let Some(button) = button.upgrade() {
                button.grab_focus();
            }
        });
    }
    (button, controls)
}

fn list_anchor(button: &gtk4::Button, column: &gtk4::Widget) -> gdk::Rectangle {
    let bounds = button
        .is_mapped()
        .then(|| button.compute_bounds(column))
        .flatten();
    if let Some(bounds) = bounds {
        return gdk::Rectangle::new(
            bounds.x().round() as i32,
            bounds.y().round() as i32,
            bounds.width().round().max(1.0) as i32,
            bounds.height().round().max(1.0) as i32,
        );
    }
    // GTK aligns the popup to the start of this rectangle but points the arrow at its center.
    let x = 8;
    let width = (column.width() - x).clamp(1, 56);
    gdk::Rectangle::new(x, (column.height() - 1).max(0), width, 1)
}

fn open_list(inner: &Rc<Inner>) {
    if inner.active_drag.borrow().is_some() {
        return;
    }
    if inner.list_popover.is_visible() {
        inner.list_popover.popdown();
        return;
    }
    let Some(ui) = ui(inner) else {
        return;
    };
    let Some(column) = inner.list_popover.parent() else {
        return;
    };
    inner
        .list_popover
        .set_pointing_to(Some(&list_anchor(&inner.list_button, &column)));
    ui.terminal.borrow_mut().popup_open = true;
    // Populate before GTK measures and maps the popup, including its first opening.
    prepare_list(inner);
    inner.list_popover.popup();
}

fn prepare_list(inner: &Rc<Inner>) {
    inner.search.set_text("");
    fill_list(inner);
}

/// Keeps the row of the bar's buttons, and the list button, at least as tall as a terminal tab.
/// A tab is as tall as its own content except on a larger interface scale, when its row is made
/// taller than that (`chrome::tab_height`); the bar follows the row there.
fn sync_tab_height(inner: &Rc<Inner>) {
    let height = crate::chrome::tab_height().round() as i32;
    inner.list_button.set_size_request(-1, height);
    inner.buttons.set_size_request(-1, height);
}

/// Move wheel input over the bar horizontally, but never intercept a popup's own scrolling.
fn install_bar_scroll(inner: &Rc<Inner>) {
    let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
    scroll.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = Rc::downgrade(inner);
    scroll.connect_scroll(move |controller, dx, dy| {
        let Some(inner) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let event_surface = controller.current_event().and_then(|event| event.surface());
        let bar_surface = inner.widget.native().and_then(|native| native.surface());
        if event_surface.is_none() || event_surface != bar_surface {
            return glib::Propagation::Proceed;
        }
        let adjustment = inner.scroll.hadjustment();
        if adjustment.upper() <= adjustment.page_size() {
            return glib::Propagation::Proceed;
        }
        let delta = if dx.abs() > dy.abs() { dx } else { dy };
        let step = if controller.unit() == gdk::ScrollUnit::Wheel {
            64.0
        } else {
            1.0
        };
        adjustment.set_value(scroll_value(
            adjustment.value(),
            delta * step,
            adjustment.lower(),
            adjustment.upper(),
            adjustment.page_size(),
        ));
        glib::Propagation::Stop
    });
    inner.widget.add_controller(scroll);
}

fn scroll_value(value: f64, delta: f64, lower: f64, upper: f64, page: f64) -> f64 {
    (value + delta).clamp(lower, (upper - page).max(lower))
}

/// Reads the file again and shows what it holds. A file that cannot be read is reported on the
/// bar and left as it is.
fn reload(inner: &Rc<Inner>) {
    trace("reload-request", None);
    if inner.active_drag.borrow().is_some() {
        inner.refresh_needed.set(true);
        return;
    }
    trace("reload-execute", None);
    let Some(path) = path(inner) else {
        return;
    };
    match Commands::load(&path) {
        Ok(list) => {
            trace("model-loaded", None);
            if inner.rendered.get() && *inner.commands.borrow() == list {
                trace("reload-unchanged", None);
                if inner.list_needed.replace(false) {
                    fill_list(inner);
                }
                return;
            }
            *inner.commands.borrow_mut() = list;
            inner.list_dirty.set(true);
            *inner.list_query.borrow_mut() = None;
            trace("model-replaced", None);
            rebuild(inner);
        }
        Err(err) => {
            quick_dialogs::report(
                parent_window(inner).as_ref(),
                text(
                    "Cannot reload quick commands",
                    "Не удалось обновить быстрые команды",
                ),
                &err.to_string(),
            );
        }
    }
    if inner.list_popover.is_visible() {
        fill_list(inner);
    }
}

fn clear(container: &gtk4::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn show_error(inner: &Rc<Inner>, message: &str) {
    stop_autoscroll(inner);
    clear(&inner.buttons);
    let label = gtk4::Label::new(Some(message));
    label.add_css_class("quick-error");
    label.set_ellipsize(pango::EllipsizeMode::End);
    crate::chrome::set_tooltip_top(&label, message);
    inner.buttons.append(&label);
}

/// What a command's button says when the pointer rests on it.
fn tooltip_parts(command: &Command) -> (&str, String, &str) {
    let what = if command.runs() {
        text("Click to run", "Щёлкните, чтобы запустить")
    } else {
        text(
            "Click to type (no Enter)",
            "Щёлкните, чтобы ввести без Enter",
        )
    };
    (
        &command.name,
        quick_dialogs::preview(&command.text, PREVIEW_LINES),
        what,
    )
}

fn attach_command_preview(widget: &impl IsA<gtk4::Widget>, command: &Command) {
    let (name, body, hint) = tooltip_parts(command);
    let escape = glib::markup_escape_text;
    crate::chrome::attach_hover_preview_markup(
        widget,
        format!(
            "<b>{}</b>\n\n<tt>{}</tt>\n\n<small>{}</small>",
            escape(name),
            escape(&body),
            escape(hint)
        ),
        gtk4::PositionType::Top,
        "quick-preview-popup",
    );
}

/// Show a plain non-interactive preview above the item.
fn attach_preview(widget: &impl IsA<gtk4::Widget>, text: String) {
    crate::chrome::attach_hover_preview(
        widget,
        text,
        gtk4::PositionType::Top,
        "quick-preview-popup",
    );
}

fn item_on_bar(item: &Item) -> bool {
    match item {
        Item::Command(command) => !command.hidden_from_bar,
        Item::Group(_) => true,
    }
}

fn rebuild(inner: &Rc<Inner>) {
    trace("rebuild", None);
    inner.rendered.set(true);
    stop_autoscroll(inner);
    clear(&inner.buttons);
    let list = inner.commands.borrow().clone();
    if !list.items.iter().any(item_on_bar) {
        let hint = gtk4::Label::new(Some(text(
            "No buttons on the bar. Open all quick commands.",
            "На панели нет кнопок. Откройте все быстрые команды.",
        )));
        hint.add_css_class("quick-hint");
        inner.buttons.append(&hint);
    }
    for (position, item) in list
        .items
        .into_iter()
        .enumerate()
        .filter(|(_, item)| item_on_bar(item))
    {
        match item {
            Item::Command(command) => inner.buttons.append(&command_button(
                inner,
                CommandLocation::Bar(position),
                command,
                None,
                None,
            )),
            Item::Group(group) => {
                let members = group
                    .commands
                    .iter()
                    .enumerate()
                    .filter(|(_, command)| !command.hidden_from_bar)
                    .map(|(command, value)| {
                        (
                            CommandLocation::Group {
                                group: position,
                                command,
                            },
                            value.clone(),
                        )
                    })
                    .collect();
                inner
                    .buttons
                    .append(&group_button(inner, position, &group, members));
            }
        }
    }

    let trailing = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    trailing.add_css_class("quick-drop-end");
    trailing.set_size_request(12, -1);
    trailing.set_hexpand(true);
    accept_top_level_drop(inner, &trailing, DropDestination::End);
    inner.buttons.append(&trailing);
    prewarm_list(inner);
}

/// Opt-in, metadata-only diagnostics; never include command text or names.
fn trace(event: &str, token: Option<&str>) {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    if std::env::var_os("KORTERM_TRACE_QUICK_DND").is_some() {
        eprintln!(
            "quick-dnd t={} token={} {event}",
            START
                .get_or_init(std::time::Instant::now)
                .elapsed()
                .as_micros(),
            token.unwrap_or("-")
        );
    }
}

fn finish_session(active: &mut Option<ActiveDrag>, token: &str) -> bool {
    if active.as_ref().is_some_and(|drag| drag.token == token) {
        active.take();
        true
    } else {
        false
    }
}

fn claim_drop(active: &mut Option<ActiveDrag>, token: &str) -> Option<DraggedItem> {
    let drag = active
        .as_mut()
        .filter(|drag| drag.token == token && !drag.queued)?;
    drag.queued = true;
    trace("drop-claimed", Some(token));
    Some(drag.item.clone())
}

fn finish_drag(inner: &Rc<Inner>, token: &str) {
    let owner = inner
        .active_drag
        .borrow()
        .as_ref()
        .filter(|drag| drag.token == token)
        .and_then(|drag| drag.owner.as_ref())
        .and_then(glib::WeakRef::upgrade);
    if !finish_session(&mut inner.active_drag.borrow_mut(), token) {
        return;
    }
    stop_autoscroll(inner);
    clear_drop_markers(inner);
    clear_widget_drop_markers(inner.list_popover.upcast_ref());
    if let Some(owner) = owner {
        owner.popdown();
    }
    // The source may have closed during drag-begin, when focus restoration was blocked.
    // Closing it again does not emit `closed`, so retry after clearing the drag session.
    give_back_focus(inner);
    let weak = Rc::downgrade(inner);
    glib::idle_add_local_once(move || {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        if inner.active_drag.borrow().is_some() {
            return;
        }
        if inner.refresh_needed.replace(false) {
            schedule_reload(&inner);
        } else if inner.list_needed.replace(false) {
            fill_list(&inner);
        }
    });
}

/// How wide the list of all commands is before the user resizes it. A command's name and its
/// first line are read at a glance at this width.
const LIST_WIDTH: i32 = 420;
/// One step of warming the rows up takes about this long, so that the interface stays responsive.
const WARM_SLICE: Duration = Duration::from_millis(2);

/// Builds the rows of the list and measures them while the interface is idle, a little at a
/// time, before the list is first opened. With hundreds of commands that work took long enough
/// to see on the first opening. An opening does the rest itself.
fn prewarm_list(inner: &Rc<Inner>) {
    let weak = Rc::downgrade(inner);
    glib::idle_add_local(move || {
        let Some(inner) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if warm_rows(&inner) {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    });
}

/// Warms the rows up for one slice; says whether any are left. A list that is open, or a drag
/// from it, is left alone: both do the work for every row themselves.
fn warm_rows(inner: &Rc<Inner>) -> bool {
    if inner.active_drag.borrow().is_some() || inner.list_popover.is_visible() {
        return false;
    }
    if inner.list_dirty.get() && !build_list_rows(inner, Some(WARM_SLICE)) {
        return true;
    }
    let started = std::time::Instant::now();
    loop {
        if inner.list_needed.get() {
            return false;
        }
        let row = inner
            .list_rows
            .borrow()
            .get(inner.warmed.get())
            .map(|entry| entry.row.clone());
        let Some(row) = row else {
            // Measuring the whole list once keeps its size for the first opening.
            inner.list_popover.measure(gtk4::Orientation::Vertical, -1);
            return false;
        };
        row.measure(gtk4::Orientation::Horizontal, -1);
        row.measure(gtk4::Orientation::Vertical, -1);
        inner.warmed.set(inner.warmed.get() + 1);
        if started.elapsed() >= WARM_SLICE {
            return true;
        }
    }
}

/// Release any source popup's modal grab so the bar can receive real GDK drops.
/// Keep its rows alive until drag-end; rebuilding them would destroy the source.
fn release_source_drag_grab(inner: &Rc<Inner>, token: String) {
    let weak = Rc::downgrade(inner);
    glib::idle_add_local_once(move || {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let owner = inner
            .active_drag
            .borrow()
            .as_ref()
            .filter(|drag| drag.token == token)
            .and_then(|drag| drag.owner.as_ref())
            .and_then(glib::WeakRef::upgrade);
        if let Some(owner) = owner {
            trace("release-source-grab", Some(&token));
            owner.popdown();
        }
    });
}

fn cancel_drag_on_escape(inner: &Rc<Inner>, key: gdk::Key) -> bool {
    if key != gdk::Key::Escape {
        return false;
    }
    // drag_cancel emits callbacks synchronously; release the borrow before calling GTK.
    let active = inner
        .active_drag
        .borrow()
        .as_ref()
        .filter(|drag| !drag.queued)
        .map(|drag| {
            (
                drag.token.clone(),
                drag.source.as_ref().and_then(glib::WeakRef::upgrade),
            )
        });
    let Some((token, source)) = active else {
        return false;
    };
    trace("escape-cancel", Some(&token));
    if let Some(source) = source {
        source.drag_cancel();
    }
    // Also clears state if the source already disappeared. A late drop cannot claim it.
    finish_drag(inner, &token);
    true
}

fn reset_activation_on_input(inner: &Rc<Inner>, widget: &impl IsA<gtk4::Widget>) {
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = Rc::downgrade(inner);
    keys.connect_key_pressed(move |_, key, _, _| {
        if let Some(inner) = weak.upgrade() {
            if cancel_drag_on_escape(&inner, key) {
                return glib::Propagation::Stop;
            }
            if inner.active_drag.borrow().is_none() {
                inner.suppress_activation.set(false);
            }
        }
        glib::Propagation::Proceed
    });
    widget.add_controller(keys);
    let press = gtk4::GestureClick::new();
    press.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = Rc::downgrade(inner);
    press.connect_pressed(move |_, _, _, _| {
        if let Some(inner) = weak.upgrade() {
            if inner.active_drag.borrow().is_none() {
                inner.suppress_activation.set(false);
            }
        }
    });
    widget.add_controller(press);
}

fn observe_popover(inner: &Rc<Inner>, popover: &gtk4::Popover) {
    reset_activation_on_input(inner, popover);
    inner
        .popovers
        .borrow_mut()
        .retain(|p| p.upgrade().is_some());
    inner.popovers.borrow_mut().push(popover.downgrade());
    let weak = Rc::downgrade(inner);
    popover.connect_map(move |p| {
        if let Some(inner) = weak.upgrade() {
            if let Some(ui) = ui(&inner) {
                ui.terminal.borrow_mut().popup_open = true;
            }
        }
        trace(
            &format!(
                "popover-map visible={} mapped={}",
                p.is_visible(),
                p.is_mapped()
            ),
            None,
        )
    });
    popover.connect_unmap(|p| {
        trace(
            &format!(
                "popover-unmap visible={} mapped={}",
                p.is_visible(),
                p.is_mapped()
            ),
            None,
        )
    });
    let weak = Rc::downgrade(inner);
    popover.connect_closed(move |_| {
        trace("popover-closed", None);
        if let Some(inner) = weak.upgrade() {
            give_back_focus(&inner);
        }
    });
}

fn configure_drop_target(inner: &Rc<Inner>, target: &gtk4::DropTarget, kind: &'static str) {
    fn event(inner: &Inner, kind: &str, event: &str) {
        let active = inner.active_drag.borrow();
        trace(
            &format!("{event} {kind}"),
            active.as_ref().map(|drag| drag.token.as_str()),
        );
    }
    let weak = Rc::downgrade(inner);
    target.connect_accept(move |_, drop| {
        let Some(inner) = weak.upgrade() else {
            return false;
        };
        // accept runs before GTK starts this drop or preloads its value. Only
        // inspect session metadata and offered formats here; validate the token in drop.
        let accepted = drop.formats().contains_type(String::static_type())
            && drop.actions().contains(gdk::DragAction::MOVE)
            && inner
                .active_drag
                .borrow()
                .as_ref()
                .is_some_and(|drag| !drag.queued);
        event(
            &inner,
            kind,
            if accepted {
                "target-accept"
            } else {
                "target-refuse"
            },
        );
        accepted
    });
    // These signals use GTK's first-wins accumulator: diagnostics must never
    // install a second action-returning handler ahead of the real motion handler.
    target
        .connect_enter(|target, x, y| target.emit_by_name::<gdk::DragAction>("motion", &[&x, &y]));
    let weak = Rc::downgrade(inner);
    target.connect_leave(move |_| {
        if let Some(inner) = weak.upgrade() {
            event(&inner, kind, "target-leave");
        }
    });
}

fn slot_relation(x: f64, start: f64, width: f64) -> Option<bool> {
    (x < start + width).then_some(x >= start + width / 2.0)
}

/// Coordinates are logical GTK coordinates, transformed into the scrolled content, not
/// adjusted a second time by the scroll offset (or by the display's scale factor).
fn viewport_slot(inner: &Inner, x: f64, y: f64) -> Option<(DropDestination, bool, gtk4::Widget)> {
    let point = inner.scroll.compute_point(
        &inner.buttons,
        &gtk4::graphene::Point::new(x as f32, y as f32),
    )?;
    let commands = inner.commands.borrow();
    let mut child = inner.buttons.first_child();
    for (position, item) in commands
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| item_on_bar(item))
    {
        let widget = child?;
        child = widget.next_sibling();
        let start = widget
            .compute_point(&inner.buttons, &gtk4::graphene::Point::new(0.0, 0.0))?
            .x();
        if let Some(after) = slot_relation(
            f64::from(point.x()),
            f64::from(start),
            f64::from(widget.width()),
        ) {
            let anchor = match item {
                Item::Command(command) => TopLevelAnchor::Command {
                    location: CommandLocation::Bar(position),
                    command: command.clone(),
                },
                Item::Group(group) => TopLevelAnchor::Group {
                    name: group.name.clone(),
                },
            };
            return Some((DropDestination::Item(anchor), after, widget));
        }
    }
    Some((
        DropDestination::End,
        true,
        inner
            .buttons
            .last_child()
            .unwrap_or_else(|| inner.buttons.clone().upcast()),
    ))
}

fn viewport_group_center(
    inner: &Inner,
    destination: &DropDestination,
    widget: &gtk4::Widget,
    x: f64,
    y: f64,
) -> Option<String> {
    if !matches!(
        inner.active_drag.borrow().as_ref().map(|drag| &drag.item),
        Some(DraggedItem::Command { .. })
    ) {
        return None;
    }
    let DropDestination::Item(TopLevelAnchor::Group { name }) = destination else {
        return None;
    };
    let point = inner
        .scroll
        .compute_point(widget, &gtk4::graphene::Point::new(x as f32, y as f32))?;
    group_center(f64::from(point.x()), widget.width()).then(|| name.clone())
}

fn mark_viewport_slot(inner: &Inner, x: f64, y: f64) {
    clear_drop_markers(inner);
    if let Some((destination, after, widget)) = viewport_slot(inner, x, y) {
        if viewport_group_center(inner, &destination, &widget, x, y).is_some() {
            widget.add_css_class("quick-drop-into");
        } else {
            mark_horizontal_half(&widget, if after { f64::MAX } else { -1.0 }, false);
        }
    }
}

fn accept_viewport_drop(inner: &Rc<Inner>) {
    let target = gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
    configure_drop_target(inner, &target, "target=viewport");
    let weak = Rc::downgrade(inner);
    target.connect_motion(move |_, x, y| {
        let Some(inner) = weak.upgrade() else {
            return gdk::DragAction::empty();
        };
        if inner
            .active_drag
            .borrow()
            .as_ref()
            .is_none_or(|drag| drag.queued)
        {
            return gdk::DragAction::empty();
        }
        mark_viewport_slot(&inner, x, y);
        update_autoscroll(&inner, inner.scroll.upcast_ref(), x, y);
        gdk::DragAction::MOVE
    });
    let weak = Rc::downgrade(inner);
    target.connect_leave(move |_| {
        if let Some(inner) = weak.upgrade() {
            stop_autoscroll(&inner);
            clear_drop_markers(&inner);
        }
    });
    let weak = Rc::downgrade(inner);
    target.connect_drop(move |_, value, x, y| {
        let Some(inner) = weak.upgrade() else {
            return false;
        };
        let Ok(token) = value.get::<String>() else {
            return false;
        };
        let Some((destination, after, widget)) = viewport_slot(&inner, x, y) else {
            return false;
        };
        let into = viewport_group_center(&inner, &destination, &widget, x, y);
        let source = claim_drop(&mut inner.active_drag.borrow_mut(), &token);
        let Some(source) = source else {
            return false;
        };
        trace("target-drop-queued viewport", Some(&token));
        stop_autoscroll(&inner);
        clear_drop_markers(&inner);
        let weak = Rc::downgrade(&inner);
        glib::idle_add_local_once(move || {
            if let Some(inner) = weak.upgrade() {
                match (source, into) {
                    (DraggedItem::Command { location, command }, Some(name)) => move_group_drop(
                        &inner,
                        location,
                        command,
                        GroupDropDestination::End { name },
                        false,
                    ),
                    (source, _) => move_top_level_drop(&inner, source, destination, after),
                }
            }
        });
        true
    });
    inner.scroll.add_controller(target);
}

fn next_drag_token() -> String {
    format!(
        "korterm-quick-dnd-{}-{}",
        std::process::id(),
        NEXT_DRAG_TOKEN.fetch_add(1, Ordering::Relaxed)
    )
}

fn stop_autoscroll(inner: &Inner) {
    inner.autoscroll_direction.set(0);
    inner.autoscroll_position.set(None);
    if let Some(timer) = inner.autoscroll_timer.borrow_mut().take() {
        timer.remove();
    }
}

fn start_autoscroll(inner: &Rc<Inner>, direction: i8) {
    if direction == 0 {
        stop_autoscroll(inner);
        return;
    }
    inner.autoscroll_direction.set(direction);
    if inner.autoscroll_timer.borrow().is_some() {
        return;
    }

    let weak = Rc::downgrade(inner);
    let timer = glib::timeout_add_local(AUTOSCROLL_INTERVAL, move || {
        let Some(inner) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let direction = inner.autoscroll_direction.get();
        if direction == 0 || inner.active_drag.borrow().is_none() || !inner.widget.is_visible() {
            inner.autoscroll_timer.borrow_mut().take();
            return glib::ControlFlow::Break;
        }

        let adjustment = inner.scroll.hadjustment();
        let lower = adjustment.lower();
        let upper = (adjustment.upper() - adjustment.page_size()).max(lower);
        let next =
            (adjustment.value() + f64::from(direction) * AUTOSCROLL_STEP).clamp(lower, upper);
        if (next - adjustment.value()).abs() < f64::EPSILON {
            inner.autoscroll_direction.set(0);
            inner.autoscroll_timer.borrow_mut().take();
            return glib::ControlFlow::Break;
        }
        adjustment.set_value(next);
        if let Some((x, y)) = inner.autoscroll_position.get() {
            mark_viewport_slot(&inner, x, y);
        }
        glib::ControlFlow::Continue
    });
    *inner.autoscroll_timer.borrow_mut() = Some(timer);
}

fn edge_direction(x: f64, y: f64, width: f64, height: f64) -> i8 {
    if width <= 0.0 || height <= 0.0 || !(0.0..=width).contains(&x) || !(0.0..=height).contains(&y)
    {
        return 0;
    }
    let edge = AUTOSCROLL_EDGE.min(width / 2.0);
    if x < edge {
        -1
    } else if x > width - edge {
        1
    } else {
        0
    }
}

fn update_autoscroll(inner: &Rc<Inner>, target: &gtk4::Widget, x: f64, y: f64) {
    let Some(point) = target.compute_point(
        &inner.scroll,
        &gtk4::graphene::Point::new(x as f32, y as f32),
    ) else {
        stop_autoscroll(inner);
        return;
    };
    let direction = edge_direction(
        f64::from(point.x()),
        f64::from(point.y()),
        f64::from(inner.scroll.width()),
        f64::from(inner.scroll.height()),
    );
    start_autoscroll(inner, direction);
    if direction != 0 {
        inner
            .autoscroll_position
            .set(Some((f64::from(point.x()), f64::from(point.y()))));
    }
}

fn clear_widget_drop_markers(widget: &gtk4::Widget) {
    widget.remove_css_class("quick-drop-before-horizontal");
    widget.remove_css_class("quick-drop-after-horizontal");
    widget.remove_css_class("quick-drop-before-vertical");
    widget.remove_css_class("quick-drop-after-vertical");
    widget.remove_css_class("quick-drop-into");
}

fn clear_drop_markers(inner: &Inner) {
    fn clear_tree(widget: &gtk4::Widget) {
        clear_widget_drop_markers(widget);
        let mut child = widget.first_child();
        while let Some(widget) = child {
            clear_tree(&widget);
            child = widget.next_sibling();
        }
    }
    clear_tree(inner.widget.upcast_ref());
    clear_tree(inner.list_popover.upcast_ref());
}

fn make_draggable(
    inner: &Rc<Inner>,
    widget: &impl IsA<gtk4::Widget>,
    item: DraggedItem,
    owner: Option<&gtk4::Popover>,
) {
    let widget = widget.as_ref().clone();
    let source_kind = if matches!(&item, DraggedItem::Group { .. }) {
        "bar-group"
    } else if widget.is::<gtk4::ListBoxRow>() {
        "all-list-row"
    } else if owner.is_some() {
        "group-command"
    } else {
        "bar-command"
    };
    let press = gtk4::GestureClick::new();
    press.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = Rc::downgrade(inner);
    press.connect_pressed(move |_, _, _, _| {
        trace(&format!("pointer-press source={source_kind}"), None);
        if let Some(inner) = weak.upgrade() {
            if inner.active_drag.borrow().is_none() {
                inner.suppress_activation.set(false);
            }
        }
    });
    press.connect_released(move |_, _, _, _| {
        trace(&format!("pointer-release source={source_kind}"), None)
    });
    widget.add_controller(press);
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = Rc::downgrade(inner);
    keys.connect_key_pressed(move |_, _, _, _| {
        if let Some(inner) = weak.upgrade() {
            if inner.active_drag.borrow().is_none() {
                inner.suppress_activation.set(false);
            }
        }
        glib::Propagation::Proceed
    });
    widget.add_controller(keys);
    let drag = gtk4::DragSource::new();
    // GtkButton/GtkMenuButton own click gestures; capture lets a movement cross the drag
    // threshold before their release activates the command or toggles the popover.
    drag.set_propagation_phase(gtk4::PropagationPhase::Capture);
    drag.set_actions(gdk::DragAction::MOVE);
    // Prepared payload belongs to this source only; it never makes the bar busy.
    let prepared = Rc::new(RefCell::new(None::<String>));
    {
        let prepared = prepared.clone();
        drag.connect_prepare(move |_, _, _| {
            let token = next_drag_token();
            trace(&format!("prepare source={source_kind}"), Some(&token));
            *prepared.borrow_mut() = Some(token.clone());
            Some(gdk::ContentProvider::for_value(&token.to_value()))
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let prepared = prepared.clone();
        let target = widget.downgrade();
        let owner = owner.map(ObjectExt::downgrade);
        drag.connect_drag_begin(move |source, _| {
            let (Some(inner), Some(token)) = (weak.upgrade(), prepared.borrow().clone()) else {
                return;
            };
            if inner.active_drag.borrow().is_some() {
                source.drag_cancel();
                return;
            }
            trace(&format!("drag-begin source={source_kind}"), Some(&token));
            inner.suppress_activation.set(true);
            inner
                .activation_epoch
                .set(inner.activation_epoch.get().wrapping_add(1));
            *inner.active_drag.borrow_mut() = Some(ActiveDrag {
                token: token.clone(),
                item: item.clone(),
                queued: false,
                owner: owner.clone(),
                source: Some(source.downgrade()),
            });
            if let Some(widget) = target.upgrade() {
                let paintable = gtk4::WidgetPaintable::new(Some(&widget));
                source.set_icon(Some(&paintable.current_image()), 0, 0);
            }
            release_source_drag_grab(&inner, token);
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let prepared = prepared.clone();
        drag.connect_drag_cancel(move |_, _, reason| {
            trace(
                &format!("drag-cancel reason={reason:?}"),
                prepared.borrow().as_deref(),
            );
            if let (Some(inner), Some(token)) = (weak.upgrade(), prepared.borrow().clone()) {
                finish_drag(&inner, &token);
            }
            false
        });
    }
    {
        let weak = Rc::downgrade(inner);
        drag.connect_drag_end(move |_, _, _| {
            if let (Some(inner), Some(token)) = (weak.upgrade(), prepared.borrow_mut().take()) {
                trace("drag-end", Some(&token));
                finish_drag(&inner, &token);
            }
        });
    }
    widget.add_controller(drag);
}

fn mark_horizontal_half(widget: &gtk4::Widget, x: f64, end: bool) -> bool {
    let after = end || x >= f64::from(widget.width().max(1)) / 2.0;
    widget.remove_css_class(if after {
        "quick-drop-before-horizontal"
    } else {
        "quick-drop-after-horizontal"
    });
    widget.add_css_class(if after {
        "quick-drop-after-horizontal"
    } else {
        "quick-drop-before-horizontal"
    });
    after
}

fn accept_top_level_drop(
    inner: &Rc<Inner>,
    widget: &impl IsA<gtk4::Widget>,
    destination: DropDestination,
) {
    let widget = widget.as_ref().clone();
    let drop = gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
    configure_drop_target(inner, &drop, "target=bar-item");
    {
        let weak = Rc::downgrade(inner);
        let target = widget.downgrade();
        let end = matches!(destination, DropDestination::End);
        drop.connect_motion(move |_, x, y| {
            let Some(inner) = weak.upgrade() else {
                return gdk::DragAction::empty();
            };
            if inner.active_drag.borrow().is_none() {
                stop_autoscroll(&inner);
                return gdk::DragAction::empty();
            }
            if let Some(widget) = target.upgrade() {
                mark_horizontal_half(&widget, x, end);
                update_autoscroll(&inner, &widget, x, y);
            } else {
                stop_autoscroll(&inner);
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let target = widget.downgrade();
        drop.connect_leave(move |_| {
            if let Some(inner) = weak.upgrade() {
                stop_autoscroll(&inner);
            }
            if let Some(widget) = target.upgrade() {
                clear_widget_drop_markers(&widget);
            }
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let destination = destination.clone();
        let target = widget.downgrade();
        drop.connect_drop(move |_, value, x, _| {
            let (Some(inner), Some(widget)) = (weak.upgrade(), target.upgrade()) else {
                return false;
            };
            stop_autoscroll(&inner);
            let after = matches!(destination, DropDestination::End)
                || x >= f64::from(widget.width().max(1)) / 2.0;
            clear_drop_markers(&inner);
            trace("target-drop", None);
            let Ok(token) = value.get::<String>() else {
                return false;
            };
            let source = claim_drop(&mut inner.active_drag.borrow_mut(), &token);
            let Some(source) = source else {
                return false;
            };
            let destination = destination.clone();
            let weak = Rc::downgrade(&inner);
            glib::idle_add_local_once(move || {
                if let Some(inner) = weak.upgrade() {
                    move_top_level_drop(&inner, source, destination, after);
                }
            });
            true
        });
    }
    widget.add_controller(drop);
}

fn top_level_position(
    list: &Commands,
    snapshot: &Commands,
    anchor: &TopLevelAnchor,
) -> Result<usize, korterm_quick::Error> {
    match anchor {
        TopLevelAnchor::Command { location, command } => {
            match list.locate_in_snapshot(snapshot, *location, command)? {
                CommandLocation::Bar(position) => Ok(position),
                CommandLocation::Group { .. } => {
                    Err(korterm_quick::Error::Invalid(if is_russian() {
                        format!(
                            "команды назначения «{}» больше нет на панели быстрых команд",
                            command.name
                        )
                    } else {
                        format!(
                            "the destination command “{}” is no longer on the quick-command bar",
                            command.name
                        )
                    }))
                }
            }
        }
        TopLevelAnchor::Group { name } => list
            .items
            .iter()
            .position(|item| matches!(item, Item::Group(group) if group.name == *name))
            .ok_or_else(|| {
                korterm_quick::Error::Invalid(if is_russian() {
                    format!("группы назначения «{name}» больше нет на панели быстрых команд")
                } else {
                    format!("the destination group “{name}” is no longer on the quick-command bar")
                })
            }),
    }
}

fn move_top_level_drop(
    inner: &Rc<Inner>,
    source: DraggedItem,
    destination: DropDestination,
    after: bool,
) {
    let Some(path) = path(inner) else {
        return;
    };
    let parent = parent_window(inner);
    let snapshot = inner.commands.borrow().clone();
    trace("save-request", None);
    let changed = korterm_quick::update(&path, move |list| {
        list.require_snapshot(&snapshot)?;
        let destination = match &destination {
            DropDestination::Item(anchor) => {
                top_level_position(list, &snapshot, anchor)? + usize::from(after)
            }
            DropDestination::End => list.items.len(),
        };
        match source {
            DraggedItem::Command { location, command } => {
                let source = list.locate_in_snapshot(&snapshot, location, &command)?;
                list.move_command(source, CommandDestination::Bar(destination))
            }
            DraggedItem::Group { name } => {
                let source = list
                    .items
                    .iter()
                    .position(|item| matches!(item, Item::Group(group) if group.name == name))
                    .ok_or_else(|| {
                        korterm_quick::Error::Invalid(if is_russian() {
                            format!("группы «{name}» больше нет на панели быстрых команд")
                        } else {
                            format!("the group “{name}” is no longer on the quick-command bar")
                        })
                    })?;
                list.move_top_level_item(source, destination)
            }
        }
    });
    trace(
        if changed.is_ok() {
            "save-complete"
        } else {
            "save-failed"
        },
        None,
    );
    match changed {
        Ok(()) => schedule_reload(inner),
        Err(err) => {
            schedule_reload(inner);
            quick_dialogs::report(
                parent.as_ref(),
                text(
                    "The quick commands were not changed",
                    "Быстрые команды не были изменены",
                ),
                &err.to_string(),
            );
        }
    }
}

fn group_position(list: &Commands, name: &str) -> Result<usize, korterm_quick::Error> {
    list.items
        .iter()
        .position(|item| matches!(item, Item::Group(group) if group.name == name))
        .ok_or_else(|| {
            korterm_quick::Error::Invalid(if is_russian() {
                format!("группы «{name}» больше нет на панели быстрых команд")
            } else {
                format!("the group “{name}” is no longer on the quick-command bar")
            })
        })
}

fn mark_vertical_half(widget: &gtk4::Widget, y: f64) -> bool {
    let after = y >= f64::from(widget.height().max(1)) / 2.0;
    widget.remove_css_class(if after {
        "quick-drop-before-vertical"
    } else {
        "quick-drop-after-vertical"
    });
    widget.add_css_class(if after {
        "quick-drop-after-vertical"
    } else {
        "quick-drop-before-vertical"
    });
    after
}

fn accept_group_drop(
    inner: &Rc<Inner>,
    widget: &impl IsA<gtk4::Widget>,
    destination: GroupDropDestination,
    into: bool,
) {
    let widget = widget.as_ref().clone();
    let drop = gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
    configure_drop_target(inner, &drop, "target=group-row");
    {
        let weak = Rc::downgrade(inner);
        let target = widget.downgrade();
        drop.connect_motion(move |_, _, y| {
            let Some(inner) = weak.upgrade() else {
                return gdk::DragAction::empty();
            };
            stop_autoscroll(&inner);
            if !matches!(
                inner.active_drag.borrow().as_ref().map(|drag| &drag.item),
                Some(DraggedItem::Command { .. })
            ) {
                return gdk::DragAction::empty();
            }
            if let Some(widget) = target.upgrade() {
                clear_widget_drop_markers(&widget);
                if into {
                    widget.add_css_class("quick-drop-into");
                } else {
                    mark_vertical_half(&widget, y);
                }
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let target = widget.downgrade();
        drop.connect_leave(move |_| {
            if let Some(inner) = weak.upgrade() {
                stop_autoscroll(&inner);
            }
            if let Some(widget) = target.upgrade() {
                clear_widget_drop_markers(&widget);
            }
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let destination = destination.clone();
        let target = widget.downgrade();
        drop.connect_drop(move |_, value, _, y| {
            let (Some(inner), Some(widget)) = (weak.upgrade(), target.upgrade()) else {
                return false;
            };
            stop_autoscroll(&inner);
            let after = !into && y >= f64::from(widget.height().max(1)) / 2.0;
            clear_drop_markers(&inner);
            trace("target-drop", None);
            let Ok(token) = value.get::<String>() else {
                return false;
            };
            if !matches!(
                inner.active_drag.borrow().as_ref().map(|drag| &drag.item),
                Some(DraggedItem::Command { .. })
            ) {
                return false;
            }
            let Some(DraggedItem::Command { location, command }) =
                claim_drop(&mut inner.active_drag.borrow_mut(), &token)
            else {
                return false;
            };
            let destination = destination.clone();
            let weak = Rc::downgrade(&inner);
            glib::idle_add_local_once(move || {
                if let Some(inner) = weak.upgrade() {
                    move_group_drop(&inner, location, command, destination, after);
                }
            });
            true
        });
    }
    widget.add_controller(drop);
}

fn group_center(x: f64, width: i32) -> bool {
    let fraction = x / f64::from(width.max(1));
    (0.25..0.75).contains(&fraction)
}

fn accept_group_button_drop(inner: &Rc<Inner>, button: &gtk4::MenuButton, name: String) {
    let drop = gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
    configure_drop_target(inner, &drop, "target=group-button");
    {
        let weak = Rc::downgrade(inner);
        let target = button.downgrade();
        drop.connect_motion(move |_, x, y| {
            let (Some(inner), Some(button)) = (weak.upgrade(), target.upgrade()) else {
                return gdk::DragAction::empty();
            };
            if inner.active_drag.borrow().is_none() {
                stop_autoscroll(&inner);
                return gdk::DragAction::empty();
            }
            update_autoscroll(&inner, button.upcast_ref(), x, y);
            clear_widget_drop_markers(button.upcast_ref());
            match inner.active_drag.borrow().as_ref().map(|drag| &drag.item) {
                Some(DraggedItem::Command { .. }) if group_center(x, button.width()) => {
                    button.add_css_class("quick-drop-into")
                }
                Some(DraggedItem::Command { .. }) => {
                    mark_horizontal_half(button.upcast_ref(), x, false);
                }
                Some(DraggedItem::Group { .. }) => {
                    mark_horizontal_half(button.upcast_ref(), x, false);
                }
                None => return gdk::DragAction::empty(),
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let target = button.downgrade();
        drop.connect_leave(move |_| {
            if let Some(inner) = weak.upgrade() {
                stop_autoscroll(&inner);
            }
            if let Some(button) = target.upgrade() {
                clear_widget_drop_markers(button.upcast_ref());
            }
        });
    }
    {
        let weak = Rc::downgrade(inner);
        let target = button.downgrade();
        drop.connect_drop(move |_, value, x, _| {
            let (Some(inner), Some(button)) = (weak.upgrade(), target.upgrade()) else {
                return false;
            };
            stop_autoscroll(&inner);
            clear_drop_markers(&inner);
            trace("target-drop", None);
            let Ok(token) = value.get::<String>() else {
                return false;
            };
            let source = claim_drop(&mut inner.active_drag.borrow_mut(), &token);
            let Some(source) = source else {
                return false;
            };
            let into =
                matches!(&source, DraggedItem::Command { .. }) && group_center(x, button.width());
            let after = x >= f64::from(button.width().max(1)) / 2.0;
            let name = name.clone();
            let weak = Rc::downgrade(&inner);
            glib::idle_add_local_once(move || {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                match source {
                    DraggedItem::Command { location, command } if into => move_group_drop(
                        &inner,
                        location,
                        command,
                        GroupDropDestination::End { name },
                        false,
                    ),
                    source => move_top_level_drop(
                        &inner,
                        source,
                        DropDestination::Item(TopLevelAnchor::Group { name }),
                        after,
                    ),
                }
            });
            true
        });
    }
    button.add_controller(drop);
}

fn move_group_drop(
    inner: &Rc<Inner>,
    source_location: CommandLocation,
    source_command: Command,
    destination: GroupDropDestination,
    after: bool,
) {
    let Some(path) = path(inner) else {
        return;
    };
    let parent = parent_window(inner);
    let snapshot = inner.commands.borrow().clone();
    trace("save-request", None);
    let changed = korterm_quick::update(&path, move |list| {
        list.require_snapshot(&snapshot)?;
        let destination = match &destination {
            GroupDropDestination::End { name } => {
                let group = group_position(list, name)?;
                let command = match &list.items[group] {
                    Item::Group(group) => group.commands.len(),
                    Item::Command(_) => unreachable!(),
                };
                CommandDestination::Group { group, command }
            }
            GroupDropDestination::Item {
                name,
                location,
                command,
            } => {
                let group = group_position(list, name)?;
                let target = list.locate_in_snapshot(&snapshot, *location, command)?;
                let CommandLocation::Group {
                    group: target_group,
                    command: target_command,
                } = target
                else {
                    return Err(korterm_quick::Error::Invalid(if is_russian() {
                        format!(
                            "команды назначения «{}» больше нет в группе «{name}»",
                            command.name
                        )
                    } else {
                        format!(
                            "the destination command “{}” is no longer in group “{name}”",
                            command.name
                        )
                    }));
                };
                if target_group != group {
                    return Err(korterm_quick::Error::Invalid(if is_russian() {
                        format!(
                            "команды назначения «{}» больше нет в группе «{name}»",
                            command.name
                        )
                    } else {
                        format!(
                            "the destination command “{}” is no longer in group “{name}”",
                            command.name
                        )
                    }));
                }
                CommandDestination::Group {
                    group,
                    command: target_command + usize::from(after),
                }
            }
        };
        let source = list.locate_in_snapshot(&snapshot, source_location, &source_command)?;
        list.move_command(source, destination)
    });
    trace(
        if changed.is_ok() {
            "save-complete"
        } else {
            "save-failed"
        },
        None,
    );
    match changed {
        Ok(()) => schedule_reload(inner),
        Err(err) => {
            schedule_reload(inner);
            quick_dialogs::report(
                parent.as_ref(),
                text(
                    "The quick commands were not changed",
                    "Быстрые команды не были изменены",
                ),
                &err.to_string(),
            );
        }
    }
}

/// The button of a group: a click opens a popover of its commands (each its own usual button,
/// stacked), a right click opens the group's own menu (rename, move, delete).
fn group_button(
    inner: &Rc<Inner>,
    position: usize,
    group: &korterm_quick::Group,
    members: Vec<(CommandLocation, Command)>,
) -> gtk4::MenuButton {
    let label = gtk4::Label::new(Some(&group.name));
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.set_max_width_chars(LABEL_CHARS);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let icon = group
        .icon
        .as_deref()
        .and_then(|icon| tabler_icons::role_image(icon, tabler_icons::Role::Toolbar))
        .unwrap_or_else(|| tabler_icons::named_image("korkit-tabler-folder-symbolic"));
    row.append(&icon);
    row.append(&label);
    row.append(&tabler_icons::named_image(
        "korkit-tabler-chevron-up-symbolic",
    ));
    let button = gtk4::MenuButton::new();
    button.set_direction(gtk4::ArrowType::Up);
    button.set_child(Some(&row));
    button.add_css_class("quick-command");
    button.add_css_class("quick-group");
    // A group is always on the bar itself, where a button has the shape of a terminal tab.
    button.add_css_class("quick-bar-button");
    button.set_focus_on_click(false);
    button.set_focusable(false);
    attach_preview(&button, group.name.clone());

    let popover = gtk4::Popover::new();
    popover.set_autohide(true);
    observe_popover(inner, &popover);
    let weak = Rc::downgrade(inner);
    popover.connect_show(move |popover| {
        if let Some(inner) = weak.upgrade() {
            if inner.suppress_activation.get() || inner.active_drag.borrow().is_some() {
                popover.popdown();
            } else {
                let others: Vec<_> = inner
                    .popovers
                    .borrow()
                    .iter()
                    .filter_map(glib::WeakRef::upgrade)
                    .filter(|other| other != popover)
                    .collect();
                for other in others {
                    other.popdown();
                }
            }
        }
    });
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    content.set_margin_top(4);
    content.set_margin_bottom(4);
    content.set_margin_start(4);
    content.set_margin_end(4);
    if members.is_empty() {
        let hint = gtk4::Label::new(Some(text(
            "No commands in this group yet",
            "В этой группе пока нет команд",
        )));
        hint.add_css_class("dim-label");
        hint.set_margin_top(4);
        hint.set_margin_bottom(4);
        accept_group_drop(
            inner,
            &hint,
            GroupDropDestination::End {
                name: group.name.clone(),
            },
            true,
        );
        content.append(&hint);
    } else {
        for (location, command) in members {
            content.append(&command_button(
                inner,
                location,
                command,
                Some(&popover),
                Some(&group.name),
            ));
        }
    }
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&content)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .max_content_height(420)
        .build();
    popover.set_child(Some(&scroll));
    popover.set_has_arrow(true);
    popover.set_position(gtk4::PositionType::Top);
    button.set_popover(Some(&popover));

    let right = gtk4::GestureClick::new();
    right.set_button(gdk::BUTTON_SECONDARY);
    {
        let weak = Rc::downgrade(inner);
        let name = group.name.clone();
        let target = button.downgrade();
        right.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            let (Some(inner), Some(button)) = (weak.upgrade(), target.upgrade()) else {
                return;
            };
            let point = button
                .compute_point(
                    &inner.widget,
                    &gtk4::graphene::Point::new(x as f32, y as f32),
                )
                .map_or((x, y), |p| (f64::from(p.x()), f64::from(p.y())));
            // The group button also owns a popover. Close it before opening the context menu;
            // otherwise the two grabs race and the next menu action can be ignored.
            if let Some(popover) = button.popover() {
                popover.popdown();
                let inner = inner.clone();
                let name = name.clone();
                glib::idle_add_local_once(move || {
                    // The group popover is only the owner being closed. It must not be
                    // re-opened when the context menu closes.
                    drop(popover);
                    group_menu(&inner, point.0, point.1, position, &name, None);
                });
            } else {
                group_menu(&inner, point.0, point.1, position, &name, None);
            }
        });
    }
    button.add_controller(right);

    let name = group.name.clone();
    make_draggable(
        inner,
        &button,
        DraggedItem::Group { name: name.clone() },
        Some(&popover),
    );
    accept_group_button_drop(inner, &button, name);
    button
}

fn command_button(
    inner: &Rc<Inner>,
    location: CommandLocation,
    command: Command,
    owner: Option<&gtk4::Popover>,
    group: Option<&str>,
) -> gtk4::Button {
    let label = gtk4::Label::new(Some(&command.name));
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.set_max_width_chars(LABEL_CHARS);
    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    if let Some(image) = command
        .icon
        .as_deref()
        .and_then(|icon| tabler_icons::image(icon, 20))
    {
        content.append(&image);
    }
    content.append(&label);
    let button = gtk4::Button::new();
    button.set_child(Some(&content));
    button.add_css_class("quick-command");
    // On the bar itself a command has the shape of a terminal tab; in a group's popover it is a
    // compact chip.
    if owner.is_none() {
        button.add_css_class("quick-bar-button");
    }
    // The keyboard stays with the terminal.
    button.set_focus_on_click(false);
    button.set_focusable(false);
    attach_command_preview(&button, &command);
    make_draggable(
        inner,
        &button,
        DraggedItem::Command {
            location,
            command: command.clone(),
        },
        owner,
    );
    if let Some(name) = group {
        accept_group_drop(
            inner,
            &button,
            GroupDropDestination::Item {
                name: name.to_string(),
                location,
                command: command.clone(),
            },
            false,
        );
    } else {
        accept_top_level_drop(
            inner,
            &button,
            DropDestination::Item(TopLevelAnchor::Command {
                location,
                command: command.clone(),
            }),
        );
    }
    {
        let weak = Rc::downgrade(inner);
        let owner = owner.map(ObjectExt::downgrade);
        let expected = command.clone();
        button.connect_clicked(move |_| {
            trace("clicked command", None);
            if let Some(inner) = weak.upgrade() {
                activate_expected_command(
                    &inner,
                    location,
                    &expected,
                    Send::AsWritten,
                    owner.as_ref().and_then(glib::WeakRef::upgrade).as_ref(),
                );
            }
        });
    }
    let owner_for_menu = owner.map(ObjectExt::downgrade);
    let right = gtk4::GestureClick::new();
    right.set_button(gdk::BUTTON_SECONDARY);
    {
        let weak = Rc::downgrade(inner);
        let target = button.downgrade();
        let owner = owner_for_menu.clone();
        right.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            let (Some(inner), Some(button)) = (weak.upgrade(), target.upgrade()) else {
                return;
            };
            // The menu hangs from the bar, which outlives a button that a reload replaces.
            let point = button
                .compute_point(
                    &inner.widget,
                    &gtk4::graphene::Point::new(x as f32, y as f32),
                )
                .map_or((x, y), |p| (f64::from(p.x()), f64::from(p.y())));
            command_menu(
                &inner,
                inner.widget.upcast_ref(),
                point,
                location,
                &command,
                owner.as_ref().and_then(glib::WeakRef::upgrade),
                None,
            );
        });
    }
    button.add_controller(right);
    button
}

/// Whether `command` matches what is typed in the search: in its name or its text, ignoring case.
#[cfg(test)]
fn matches(command: &Command, query: &str) -> bool {
    indexed_match(
        &command.name.to_lowercase(),
        &command.text.to_lowercase(),
        &normalized_query(query),
    )
}

fn fill_list(inner: &Rc<Inner>) {
    trace("fill-list-request", None);
    if inner.active_drag.borrow().is_some() {
        inner.list_needed.set(true);
        return;
    }
    trace("fill-list-execute", None);
    inner.list_needed.set(false);
    ensure_list_rows(inner);
    let query = normalized_query(&inner.search.text());
    if inner.list_query.borrow().as_deref() == Some(query.as_str()) {
        trace("list-filter-cached", None);
        return;
    }
    let (listed, first) = {
        let rows = inner.list_rows.borrow();
        let mut listed = Vec::new();
        let mut first = None;
        for entry in rows.iter() {
            let found = indexed_match(&entry.name_lower, &entry.text_lower, &query);
            entry.matches.set(found);
            if found {
                listed.push(entry.location);
                if first.is_none() {
                    first = Some(entry.row.clone());
                }
            }
        }
        (listed, first)
    };
    *inner.listed.borrow_mut() = listed;
    *inner.list_query.borrow_mut() = Some(query);
    inner
        .list_empty
        .set_text(if inner.list_rows.borrow().is_empty() {
            text("No quick commands yet", "Быстрых команд пока нет")
        } else {
            text("Nothing matches", "Ничего не найдено")
        });
    // The GTK filter reads the cache; never hold its borrow while calling GTK.
    inner.list.invalidate_filter();
    inner.list.select_row(first.as_ref());
    trace("list-filter-applied", None);
}

fn cached_row_command(inner: &Inner, index: i32) -> Option<(CommandLocation, Command)> {
    let index = usize::try_from(index).ok()?;
    inner
        .list_rows
        .borrow()
        .get(index)
        .filter(|entry| entry.matches.get())
        .map(|entry| (entry.location, entry.command.clone()))
}

fn selected_list_command(inner: &Inner) -> Option<(CommandLocation, Command)> {
    inner
        .list
        .selected_row()
        .and_then(|row| cached_row_command(inner, row.index()))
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

fn move_list_selection(inner: &Rc<Inner>, direction: i32) {
    if inner.active_drag.borrow().is_some() {
        return;
    }
    // Flush a pending debounced search before navigating its results.
    fill_list(inner);
    let visible: Vec<_> = inner
        .list_rows
        .borrow()
        .iter()
        .filter(|entry| entry.matches.get())
        .map(|entry| entry.row.clone())
        .collect();
    let selected = inner.list.selected_row();
    let current = selected
        .as_ref()
        .and_then(|selected| visible.iter().position(|row| row == selected));
    let Some(index) = selection_index(current, visible.len(), direction) else {
        return;
    };
    inner.list.select_row(Some(&visible[index]));
    reveal_list_selection(inner);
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
        // Filtering can queue a fresh allocation. Wait for one layout before revealing the row.
        inner.selection_scroll_tick.borrow_mut().take();
        if inner.list_popover.is_mapped() {
            reveal_list_selection(&inner);
        }
        glib::ControlFlow::Break
    });
    *inner.selection_scroll_tick.borrow_mut() = Some(tick);
}

fn reveal_list_selection(inner: &Inner) {
    let Some(row) = inner.list.selected_row() else {
        return;
    };
    if cached_row_command(inner, row.index()).is_none() {
        return;
    }
    let Some(bounds) = row.compute_bounds(&inner.list) else {
        return;
    };
    let adjustment = inner.list_scroll.vadjustment();
    adjustment.clamp_page(
        f64::from(bounds.y()),
        f64::from(bounds.y() + bounds.height()),
    );
}

/// Brings the rows of the list up to the model in full, before the list is shown.
fn ensure_list_rows(inner: &Rc<Inner>) {
    build_list_rows(inner, None);
}

/// Builds the rows of the list for the model, as far as `slice` of time allows (all of them
/// without a limit); says whether the list is complete. A later call goes on where an earlier
/// one stopped, as long as the model is still the same one.
fn build_list_rows(inner: &Rc<Inner>, slice: Option<Duration>) -> bool {
    if !inner.list_dirty.get() {
        return true;
    }
    let continuing = {
        let model = inner.commands.borrow();
        0 < inner.built.get()
            && inner.built.get() < model.iter_commands().count()
            && inner.built_model.borrow().as_ref() == Some(&*model)
    };
    if !continuing {
        trace("list-rows-build-begin", None);
        inner.list_rows.borrow_mut().clear();
        while let Some(row) = inner.list.row_at_index(0) {
            inner.list.remove(&row);
        }
        inner.built.set(0);
        *inner.list_query.borrow_mut() = None;
    }
    *inner.built_model.borrow_mut() = Some(inner.commands.borrow().clone());
    // The rest of the model; the borrow ends before any widget is made.
    let commands: Vec<_> = inner
        .commands
        .borrow()
        .iter_commands()
        .skip(inner.built.get())
        .map(|(location, command)| (location, command.clone()))
        .collect();
    let (started, before) = (std::time::Instant::now(), inner.built.get());
    let mut made = 0;
    for (location, command) in &commands {
        let row = make_list_row(inner, *location, command);
        let entry = CachedListRow {
            row: row.clone(),
            location: *location,
            name_lower: command.name.to_lowercase(),
            text_lower: command.text.to_lowercase(),
            command: command.clone(),
            matches: Cell::new(true),
        };
        inner.list_rows.borrow_mut().push(entry);
        inner.list.append(&row);
        made += 1;
        if slice.is_some_and(|slice| started.elapsed() >= slice) {
            break;
        }
    }
    inner.built.set(before + made);
    if made < commands.len() {
        return false;
    }
    inner.list_dirty.set(false);
    inner.warmed.set(0);
    *inner.built_model.borrow_mut() = None;
    trace("list-rows-build-end", None);
    true
}

fn make_list_row(
    inner: &Rc<Inner>,
    location: CommandLocation,
    command: &Command,
) -> gtk4::ListBoxRow {
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 3);
    column.set_margin_top(6);
    column.set_margin_bottom(6);
    column.set_margin_start(6);
    column.set_margin_end(6);
    let name = gtk4::Label::new(Some(&command.name));
    name.set_xalign(0.0);
    name.add_css_class("heading");
    let heading = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    if let Some(image) = command
        .icon
        .as_deref()
        .and_then(|icon| tabler_icons::image(icon, 22))
    {
        heading.append(&image);
    }
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.set_max_width_chars(48);
    heading.append(&name);
    let first = quick_dialogs::preview(&command.text, 1);
    let body = gtk4::Label::new(Some(&first));
    body.set_xalign(0.0);
    body.set_ellipsize(pango::EllipsizeMode::End);
    body.set_max_width_chars(48);
    body.add_css_class("quick-preview");
    column.append(&heading);
    column.append(&body);
    if command.hidden_from_bar {
        let status = gtk4::Label::new(Some(text("Not on bar", "Не на панели")));
        status.set_xalign(0.0);
        column.append(&status);
    }
    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    column.set_hexpand(true);
    content.append(&column);
    let more = tabler_icons::named_button("korkit-tabler-dots-vertical-symbolic");
    more.add_css_class("flat");
    more.set_size_request(28, 28);
    more.set_valign(gtk4::Align::Center);
    let label = text("Command actions", "Действия с командой");
    more.update_property(&[gtk4::accessible::Property::Label(label)]);
    crate::chrome::set_tooltip(&more, label);
    content.append(&more);
    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&content));
    attach_command_preview(&row, command);
    if !command.hidden_from_bar {
        make_draggable(
            inner,
            &row,
            DraggedItem::Command {
                location,
                command: command.clone(),
            },
            Some(&inner.list_popover),
        );
    }
    {
        let weak = Rc::downgrade(inner);
        let command = command.clone();
        more.connect_clicked(move |button| {
            if let Some(inner) = weak.upgrade() {
                list_command_menu(
                    &inner,
                    button,
                    f64::from(button.width()) / 2.0,
                    0.0,
                    location,
                    &command,
                );
            }
        });
    }
    let right = gtk4::GestureClick::new();
    right.set_button(gdk::BUTTON_SECONDARY);
    {
        let weak = Rc::downgrade(inner);
        let target = row.downgrade();
        let command = command.clone();
        right.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            let (Some(inner), Some(row)) = (weak.upgrade(), target.upgrade()) else {
                return;
            };
            list_command_menu(&inner, &row, x, y, location, &command);
        });
    }
    row.add_controller(right);
    row
}

/// Dismisses context menus nested directly in the list popover.
fn close_list_context_menus(parent: &gtk4::Widget) -> bool {
    let mut dismissed = false;
    let mut child = parent.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        let Some(menu) = widget.downcast_ref::<gtk4::Popover>() else {
            continue;
        };
        // Hover previews (`quick-preview-popup`) are also parented to the list's content box;
        // only dismiss command context menus here.
        if !menu.has_css_class("korterm-context-menu") {
            continue;
        }
        if menu.is_visible() || menu.is_mapped() {
            dismissed = true;
            menu.popdown();
        }
    }
    dismissed
}

fn list_command_menu(
    inner: &Rc<Inner>,
    widget: &impl IsA<gtk4::Widget>,
    x: f64,
    y: f64,
    location: CommandLocation,
    command: &Command,
) {
    let Some(parent) = inner.list_popover.child() else {
        return;
    };
    // Nest the menu in the list popover so opening it does not dismiss the list or reset its
    // search and scroll position.
    close_list_context_menus(&parent);
    let (x, y) = widget
        .compute_point(&parent, &gtk4::graphene::Point::new(x as f32, y as f32))
        .map(|point| (f64::from(point.x()), f64::from(point.y())))
        .unwrap_or((0.0, 0.0));
    command_menu(
        inner,
        &parent,
        (x, y),
        location,
        command,
        None,
        Some(inner.list_popover.clone()),
    );
}

fn command_at(inner: &Rc<Inner>, location: CommandLocation) -> Option<Command> {
    inner.commands.borrow().command_at(location).cloned()
}

fn activate_expected_command(
    inner: &Rc<Inner>,
    location: CommandLocation,
    expected: &Command,
    how: Send,
    owner: Option<&gtk4::Popover>,
) {
    if command_at(inner, location).as_ref() != Some(expected) {
        trace("activation-stale", None);
        return;
    }
    activate_command(inner, location, how, owner);
}

/// Closes the owning popover before sending, so it cannot keep keyboard input or cover a
/// confirmation dialog. Sending on idle lets GTK finish the activation and `closed` signals.
fn activate_command(
    inner: &Rc<Inner>,
    location: CommandLocation,
    how: Send,
    owner: Option<&gtk4::Popover>,
) {
    trace("activation", None);
    if inner.active_drag.borrow().is_some() || inner.suppress_activation.get() {
        trace("activation-refused", None);
        return;
    }
    let Some(command) = command_at(inner, location) else {
        return;
    };
    if let Some(owner) = owner {
        owner.popdown();
    }
    let epoch = inner.activation_epoch.get().wrapping_add(1);
    inner.activation_epoch.set(epoch);
    let weak = Rc::downgrade(inner);
    glib::idle_add_local_once(move || {
        if let Some(inner) = weak.upgrade() {
            if inner.activation_epoch.get() == epoch
                && inner.active_drag.borrow().is_none()
                && !inner.suppress_activation.get()
                && command_at(&inner, location).as_ref() == Some(&command)
            {
                if let Some(ui) = ui(&inner) {
                    ui.send_quick(&command, how);
                }
            }
        }
    });
}

fn font(inner: &Rc<Inner>) -> Option<(String, f32)> {
    let ui = ui(inner)?;
    let t = ui.terminal.borrow();
    Some((t.font.family.clone(), crate::focused_points(&t)))
}

fn open_editor(inner: &Rc<Inner>, editing: Option<(CommandLocation, Command)>, initial: Command) {
    let (Some(parent), Some(path)) = (parent_window(inner), path(inner)) else {
        return;
    };
    quick_dialogs::editor(CommandForm {
        parent,
        path,
        editing,
        destination: quick_dialogs::NewCommandAt::BarEnd,
        initial,
        font: font(inner),
        done: bind(inner, reload),
    });
}

fn new_command(inner: &Rc<Inner>) {
    open_editor(inner, None, Command::default());
}

fn new_command_in_group(inner: &Rc<Inner>, group: &str) {
    let (Some(parent), Some(path)) = (parent_window(inner), path(inner)) else {
        return;
    };
    quick_dialogs::editor(CommandForm {
        parent,
        path,
        editing: None,
        destination: quick_dialogs::NewCommandAt::Group(group.to_string()),
        initial: Command::default(),
        font: font(inner),
        done: bind(inner, reload),
    });
}

fn edit_command(inner: &Rc<Inner>, location: CommandLocation, command: &Command) {
    open_editor(inner, Some((location, command.clone())), command.clone());
}

/// Changes the list from what the bar showed: `edit` gets where the command is now.
fn change_at(
    inner: &Rc<Inner>,
    location: CommandLocation,
    command: &Command,
    edit: impl FnOnce(&mut Commands, CommandLocation) -> Result<(), korterm_quick::Error>,
) {
    let Some(path) = path(inner) else {
        return;
    };
    let parent = parent_window(inner);
    let command = command.clone();
    let snapshot = inner.commands.borrow().clone();
    quick_dialogs::change(parent.as_ref(), &path, &bind(inner, reload), |list| {
        let at = list.locate_in_snapshot(&snapshot, location, &command)?;
        edit(list, at)
    });
}

fn delete_command(inner: &Rc<Inner>, location: CommandLocation, command: &Command) {
    let (Some(parent), Some(path)) = (parent_window(inner), path(inner)) else {
        return;
    };
    quick_dialogs::delete(
        &parent,
        path,
        location,
        command.clone(),
        inner.commands.borrow().clone(),
        bind(inner, reload),
    );
}

fn set_command_icon(inner: &Rc<Inner>, location: CommandLocation, command: &Command) {
    let current = command.icon.clone();
    let command = command.clone();
    let snapshot = inner.commands.borrow().clone();
    let weak = Rc::downgrade(inner);
    tabler_icons::pick(
        parent_window(inner).as_ref(),
        current.as_deref(),
        move |selected| {
            if let Some(inner) = weak.upgrade() {
                let Some(path) = path(&inner) else {
                    return;
                };
                quick_dialogs::change(
                    parent_window(&inner).as_ref(),
                    &path,
                    &bind(&inner, reload),
                    |list| {
                        let at = list.locate_in_snapshot(&snapshot, location, &command)?;
                        list.set_icon(at, selected.as_deref())
                    },
                );
            }
        },
    );
}

fn set_group_icon(inner: &Rc<Inner>, name: &str) {
    let expected = inner
        .commands
        .borrow()
        .items
        .iter()
        .find_map(|item| match item {
            Item::Group(group) if group.name == name => Some(group.clone()),
            _ => None,
        });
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
            let Some(path) = path(&inner) else {
                return;
            };
            quick_dialogs::change(
                parent_window(&inner).as_ref(),
                &path,
                &bind(&inner, reload),
                |list| {
                    let position = group_position(list, &expected.name)?;
                    if !matches!(&list.items[position], Item::Group(group) if group == &expected) {
                        return Err(korterm_quick::Error::Invalid(
                            text(
                                "the group changed while its icon picker was open; try again",
                                "группа изменилась, пока было открыто окно выбора значка; повторите попытку",
                            )
                            .into(),
                        ));
                    }
                    list.set_group_icon(position, selected.as_deref())
                },
            );
        },
    );
}

/// `owner` is the popover the command was in, if any. Choosing an action closes it, as it does
/// any menu; a click elsewhere closes only the menu, and the owner stays and keeps working.
/// `terminal_owner` is closed when Run or Type returns input to the terminal, and before
/// actions that open a dialog so the dialog receives focus without a popup grab.
fn command_menu(
    inner: &Rc<Inner>,
    parent: &gtk4::Widget,
    point: (f64, f64),
    location: CommandLocation,
    command: &Command,
    owner: Option<gtk4::Popover>,
    terminal_owner: Option<gtk4::Popover>,
) {
    let (x, y) = point;
    let on = |f: fn(&Rc<Inner>, CommandLocation, &Command)| {
        let command = command.clone();
        bind(inner, move |inner| f(inner, location, &command))
    };
    let terminal_owner = owner
        .clone()
        .or(terminal_owner)
        .map(|owner| owner.downgrade());
    let close_owner_then = |run: Rc<dyn Fn()>| -> Rc<dyn Fn()> {
        let owner = terminal_owner.clone();
        Rc::new(move || {
            if let Some(owner) = owner.as_ref().and_then(glib::WeakRef::upgrade) {
                owner.popdown();
            }
            run();
        })
    };
    let run_command = command.clone();
    let type_command = command.clone();
    let run_owner = terminal_owner.clone();
    let type_owner = terminal_owner.clone();
    let mut items = vec![
        item(
            text("Run", "Запустить"),
            "korkit-tabler-player-play-symbolic",
            bind(inner, move |inner| {
                let owner = run_owner.as_ref().and_then(glib::WeakRef::upgrade);
                activate_expected_command(inner, location, &run_command, Send::Run, owner.as_ref())
            }),
        ),
        item(
            text("Type without Enter", "Ввести без Enter"),
            "korkit-tabler-keyboard-symbolic",
            bind(inner, move |inner| {
                let owner = type_owner.as_ref().and_then(glib::WeakRef::upgrade);
                activate_expected_command(
                    inner,
                    location,
                    &type_command,
                    Send::Type,
                    owner.as_ref(),
                )
            }),
        ),
        MenuItem::Separator,
        item(
            text("Edit…", "Изменить…"),
            "korkit-tabler-edit-symbolic",
            close_owner_then(on(edit_command)),
        ),
        item(
            text("Set icon…", "Выбрать значок…"),
            "korkit-tabler-icons-symbolic",
            close_owner_then(on(set_command_icon)),
        ),
        item(
            text("Duplicate", "Дублировать"),
            "korkit-tabler-copy-symbolic",
            on(|inner, location, command| {
                change_at(inner, location, command, |list, at| {
                    list.duplicate_command(at)
                })
            }),
        ),
    ];
    {
        let weak = Rc::downgrade(inner);
        let command = command.clone();
        let parent = parent.downgrade();
        items.push(item(
            text("Move to group…", "Переместить в группу…"),
            "korkit-tabler-folder-symbolic",
            Rc::new(move || {
                if let (Some(inner), Some(parent)) = (weak.upgrade(), parent.upgrade()) {
                    move_to_group_menu(&inner, &parent, x, y, location, &command);
                }
            }),
        ));
    }
    items.push(MenuItem::Separator);
    items.push(item(
        text("Add command…", "Добавить команду…"),
        "korkit-tabler-plus-symbolic",
        close_owner_then(bind(inner, new_command)),
    ));
    items.push(item(
        text("New group…", "Новая группа…"),
        "korkit-tabler-folder-plus-symbolic",
        close_owner_then(bind(inner, new_group)),
    ));
    items.push(MenuItem::Separator);
    items.push(item(
        if command.hidden_from_bar {
            text("Show on bar", "Вернуть на панель")
        } else {
            text("Remove from bar", "Убрать с панели")
        },
        "korkit-tabler-list-symbolic",
        on(|inner, location, command| {
            change_at(inner, location, command, |list, at| {
                list.set_hidden_from_bar(at, !command.hidden_from_bar)
            });
        }),
    ));
    items.push(danger(
        text("Delete from list…", "Полностью удалить из списка…"),
        "korkit-tabler-trash-symbolic",
        close_owner_then(on(delete_command)),
    ));
    if let Some(list) = inner.list_popover.child().filter(|list| list == parent) {
        popup_list_context_menu(&list, x, y, items);
    } else {
        popup_menu_owned(parent, x, y, items, owner);
    }
}

fn popup_list_context_menu(parent: &gtk4::Widget, x: f64, y: f64, items: Vec<MenuItem>) {
    let menu = gtk4::Popover::new();
    // Giving a nested popup its own grab can leave the list mapped without a grab after
    // dismissal, particularly on X11. The list alone handles clicks outside both surfaces.
    menu.set_autohide(false);
    menu.set_has_arrow(false);
    menu.set_halign(gtk4::Align::Start);
    menu.set_parent(parent);
    menu.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    fill_menu(&menu, items);
    menu.connect_closed(|menu| {
        let menu = menu.clone();
        glib::idle_add_local_once(move || {
            if menu.parent().is_some() {
                menu.unparent();
            }
        });
    });
    menu.popup();
}

/// A menu for something in `owner`. See `command_menu`.
fn popup_menu_owned(
    parent: &impl IsA<gtk4::Widget>,
    x: f64,
    y: f64,
    items: Vec<MenuItem>,
    owner: Option<gtk4::Popover>,
) {
    let Some(owner) = owner else {
        popup_menu(parent, x, y, items);
        return;
    };
    let action_taken = Rc::new(Cell::new(false));
    let items = items
        .into_iter()
        .map(|entry| match entry {
            MenuItem::Action {
                label,
                icon,
                run,
                danger,
            } => {
                let owner = owner.downgrade();
                let action_taken = Rc::clone(&action_taken);
                let run: Rc<dyn Fn()> = Rc::new(move || {
                    action_taken.set(true);
                    if let Some(owner) = owner.upgrade() {
                        owner.popdown();
                    }
                    run();
                });
                MenuItem::Action {
                    label,
                    icon,
                    run,
                    danger,
                }
            }
            separator => separator,
        })
        .collect();
    let owner = owner.downgrade();
    let action_taken_for_close = Rc::clone(&action_taken);
    popup_menu_then(parent, x, y, items, move || {
        if action_taken_for_close.get() {
            return;
        }
        glib::idle_add_local_once({
            let owner = owner.clone();
            move || {
                if let Some(owner) = owner.upgrade().filter(|owner| owner.is_visible()) {
                    owner.popdown();
                    owner.popup();
                }
            }
        });
    });
}

/// The group choices for a command, as a second menu at the same place; mirrors the host list's
/// own "Move to group…" (`hosts_panel.rs::move_menu`).
fn move_to_group_menu(
    inner: &Rc<Inner>,
    parent: &gtk4::Widget,
    x: f64,
    y: f64,
    location: CommandLocation,
    command: &Command,
) {
    let commands = inner.commands.borrow();
    let current = match location {
        CommandLocation::Group { group, .. } => match commands.items.get(group) {
            Some(Item::Group(group)) => Some(group.name.clone()),
            _ => None,
        },
        CommandLocation::Bar(_) => None,
    };
    let names: Vec<String> = commands
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Group(group) => Some(group.name.clone()),
            Item::Command(_) => None,
        })
        .collect();
    drop(commands);

    let mut items = Vec::new();
    for name in names {
        if current.as_deref() == Some(name.as_str()) {
            continue;
        }
        let weak = Rc::downgrade(inner);
        let command = command.clone();
        let target = name.clone();
        items.push(item(
            &name,
            "korkit-tabler-folder-symbolic",
            Rc::new(move || {
                if let Some(inner) = weak.upgrade() {
                    change_at(&inner, location, &command, |list, at| {
                        let Some((group, command)) =
                            list.items
                                .iter()
                                .enumerate()
                                .find_map(|(index, item)| match item {
                                    Item::Group(group) if group.name == target => {
                                        Some((index, group.commands.len()))
                                    }
                                    _ => None,
                                })
                        else {
                            return Err(korterm_quick::Error::Invalid(if is_russian() {
                                format!("группы «{target}» больше нет в списке")
                            } else {
                                format!("the group “{target}” is no longer in the list")
                            }));
                        };
                        list.move_command(at, CommandDestination::Group { group, command })
                    });
                }
            }),
        ));
    }
    if current.is_some() {
        let weak = Rc::downgrade(inner);
        let command = command.clone();
        items.push(item(
            text("No group", "Без группы"),
            "korkit-tabler-circle-off-symbolic",
            Rc::new(move || {
                if let Some(inner) = weak.upgrade() {
                    change_at(&inner, location, &command, |list, at| {
                        list.move_command(at, CommandDestination::Bar(list.items.len()))
                    });
                }
            }),
        ));
    }
    if items.is_empty() {
        items.push(item(
            text("No other groups yet", "Других групп пока нет"),
            "korkit-tabler-info-circle-symbolic",
            Rc::new(|| {}),
        ));
    }
    if let Some(list) = inner.list_popover.child().filter(|list| list == parent) {
        popup_list_context_menu(&list, x, y, items);
    } else {
        popup_menu(parent, x, y, items);
    }
}

fn new_group(inner: &Rc<Inner>) {
    let (Some(parent), Some(path)) = (parent_window(inner), path(inner)) else {
        return;
    };
    quick_dialogs::group_dialog(quick_dialogs::GroupForm {
        parent,
        path,
        existing: None,
        done: bind(inner, reload),
    });
}

fn rename_group_dialog(inner: &Rc<Inner>, name: &str) {
    let (Some(parent), Some(path)) = (parent_window(inner), path(inner)) else {
        return;
    };
    quick_dialogs::group_dialog(quick_dialogs::GroupForm {
        parent,
        path,
        existing: Some(name.to_string()),
        done: bind(inner, reload),
    });
}

fn delete_group(inner: &Rc<Inner>, position: usize, name: &str) {
    let (Some(parent), Some(path)) = (parent_window(inner), path(inner)) else {
        return;
    };
    let expected = {
        let commands = inner.commands.borrow();
        match commands.items.get(position) {
            Some(Item::Group(group)) if group.name == name => Some(group.clone()),
            _ => commands.items.iter().find_map(|item| match item {
                Item::Group(group) if group.name == name => Some(group.clone()),
                _ => None,
            }),
        }
    };
    if let Some(expected) = expected {
        quick_dialogs::delete_group(&parent, path, expected, bind(inner, reload));
    }
}

fn group_menu(
    inner: &Rc<Inner>,
    x: f64,
    y: f64,
    position: usize,
    name: &str,
    owner: Option<gtk4::Popover>,
) {
    let add = {
        let name = name.to_string();
        bind(inner, move |inner| new_command_in_group(inner, &name))
    };
    let rename = {
        let name = name.to_string();
        bind(inner, move |inner| rename_group_dialog(inner, &name))
    };
    let delete = {
        let name = name.to_string();
        bind(inner, move |inner| delete_group(inner, position, &name))
    };
    let icon = {
        let name = name.to_string();
        bind(inner, move |inner| set_group_icon(inner, &name))
    };
    let items = vec![
        item(
            text("Add command…", "Добавить команду…"),
            "korkit-tabler-plus-symbolic",
            add,
        ),
        item(
            text("Rename group…", "Переименовать группу…"),
            "korkit-tabler-edit-symbolic",
            rename,
        ),
        item(
            text("Set icon…", "Выбрать значок…"),
            "korkit-tabler-icons-symbolic",
            icon,
        ),
        MenuItem::Separator,
        danger(
            text("Delete group…", "Удалить группу…"),
            "korkit-tabler-trash-symbolic",
            delete,
        ),
    ];
    popup_menu_owned(&inner.widget, x, y, items, owner);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str, text: &str) -> Command {
        Command {
            name: name.into(),
            text: text.into(),
            icon: None,
            confirm: false,
            hidden_from_bar: false,
        }
    }

    #[test]
    fn bar_keeps_builtin_nord_surfaces_without_the_own_colors_class() {
        assert!(!STYLE.contains("window.korterm-own-colors"));
        assert!(!STYLE.contains("@theme_fg_color"));
        assert!(STYLE.contains(".quick-bar { background-color: #3b4252; color: #fdfdfd; }"));
        assert!(STYLE.contains("popover.quick-all-popover entry {\n    background-color: #2e3440;"));
        assert!(STYLE.contains(
            "popover.quick-all-popover > contents {\n    background-image: none;\n    background-color: #3b4252;\n    color: #d8dee9;\n    border: 1px solid #4c566a;"
        ));
        assert!(STYLE.contains(
            "popover.quick-all-popover > arrow {\n    background-image: none;\n    background-color: #3b4252;\n    border-color: #4c566a;\n    box-shadow: none;"
        ));
        assert!(STYLE.contains(
            ".quick-bar popover:not(.quick-preview-popup):not(.header-action-preview) > contents {\n    background-image: none;\n    background-color: #3b4252;\n    color: #d8dee9;\n    border: 1px solid #4c566a;"
        ));
        assert!(STYLE.contains(
            ".quick-bar popover:not(.quick-preview-popup):not(.header-action-preview) > arrow {"
        ));
    }

    #[test]
    fn quick_group_buttons_inherit_theme_contrast_and_block_desktop_bleed() {
        assert!(STYLE.contains(".quick-bar .quick-group > button:backdrop"));
        assert!(STYLE.contains(".quick-bar .quick-group > button arrow"));
        let start = STYLE
            .find(".quick-bar .quick-command.quick-group {")
            .unwrap();
        let end = start + STYLE[start..].find('}').unwrap();
        let group_rule = &STYLE[start..end];
        assert!(group_rule.contains("color: #fdfdfd;"));
        assert!(!group_rule.contains("#eceff4"));
    }

    #[test]
    fn keyboard_selection_stays_within_visible_results() {
        assert_eq!(selection_index(None, 0, 1), None);
        assert_eq!(selection_index(None, 3, 1), Some(0));
        assert_eq!(selection_index(None, 3, -1), Some(2));
        assert_eq!(selection_index(Some(0), 3, -1), Some(0));
        assert_eq!(selection_index(Some(2), 3, 1), Some(2));
        assert_eq!(selection_index(Some(1), 3, -1), Some(0));
        assert_eq!(selection_index(Some(1), 3, 1), Some(2));
    }

    #[test]
    fn wheel_scroll_clamps_to_the_horizontal_viewport() {
        assert_eq!(scroll_value(0.0, 64.0, 0.0, 1000.0, 200.0), 64.0);
        assert_eq!(scroll_value(790.0, 64.0, 0.0, 1000.0, 200.0), 800.0);
        assert_eq!(scroll_value(20.0, -64.0, 0.0, 1000.0, 200.0), 0.0);
        assert_eq!(scroll_value(0.0, 64.0, 0.0, 100.0, 200.0), 0.0);
        assert_eq!(scroll_value(10.0, -64.0, 10.0, 1000.0, 200.0), 10.0);
    }

    #[test]
    #[ignore = "needs a GTK display"]
    fn gtk_list_anchors_to_the_terminal_column_with_or_without_the_bar() {
        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let bar = QuickBar::new();
        let window = gtk4::Window::new();
        window.set_default_size(900, 600);
        let body = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        let hosts = gtk4::Label::new(Some("SSH hosts"));
        hosts.set_width_request(240);
        body.append(&hosts);
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        column.set_hexpand(true);
        let terminal = gtk4::Label::new(Some("Terminal"));
        terminal.set_vexpand(true);
        column.append(&terminal);
        column.append(&bar.widget);
        body.append(&column);
        window.set_child(Some(&body));
        window.present();

        let inner = &bar.inner;
        inner.list_popover.set_parent(&column);
        let pump = || {
            let until = std::time::Instant::now() + Duration::from_millis(150);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        for shown in [true, false] {
            bar.widget.set_visible(shown);
            pump();
            let rect = list_anchor(&inner.list_button, column.upcast_ref());
            assert!(rect.x() < 40, "x must be local to the terminal column");
            if shown {
                assert!(inner.list_button.is_mapped());
                assert!(rect.width() > 1);
                assert!(rect.y() >= terminal.height());
                assert!(rect.y() + rect.height() <= column.height());
            } else {
                assert!(!inner.list_button.is_mapped());
                assert_eq!(rect, gdk::Rectangle::new(8, column.height() - 1, 56, 1));
                assert!(inner.list_popover.has_arrow());
            }
            inner.list_popover.set_pointing_to(Some(&rect));
            inner.list_popover.popup();
            pump();
            let surface = inner.list_popover.surface().unwrap();
            let popup = surface.clone().downcast::<gdk::Popup>().unwrap();
            let bounds = column.compute_bounds(&window).unwrap();
            let content = inner.list_popover.child().unwrap();
            let content_bounds = content.compute_bounds(&inner.list_popover).unwrap();
            let x = popup.position_x() + content_bounds.x() as i32;
            let bottom =
                popup.position_y() + content_bounds.y() as i32 + content_bounds.height() as i32;
            assert!(x >= bounds.x() as i32, "list must not cover SSH hosts");
            assert!((bottom - (bounds.y() as i32 + rect.y())).abs() < 48);
            inner.list_popover.popdown();
        }
        inner.list_popover.unparent();
        window.close();
    }

    #[test]
    #[ignore = "needs a GTK display"]
    fn gtk_group_popover_opens_above_the_bar() {
        fn wait_until(what: &str, mut ready: impl FnMut() -> bool, diag: impl Fn() -> String) {
            let context = glib::MainContext::default();
            let timeout = Duration::from_secs(5);
            let deadline = std::time::Instant::now() + timeout;
            loop {
                while context.pending() {
                    context.iteration(false);
                }
                if ready() {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out after {timeout:?} waiting for {what}; {}",
                    diag()
                );
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let bar = QuickBar::new();
        *bar.inner.commands.borrow_mut() = Commands {
            items: vec![Item::Group(korterm_quick::Group {
                name: "System".into(),
                icon: None,
                commands: vec![
                    command("Disk usage", "df -h\n"),
                    command("Memory & load", "free -h\n"),
                ],
            })],
        };
        rebuild(&bar.inner);
        bar.set_enabled(true);

        let window = gtk4::Window::new();
        window.set_default_size(900, 600);
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let terminal = gtk4::Label::new(Some("Terminal"));
        terminal.set_vexpand(true);
        column.append(&terminal);
        column.append(&bar.widget);
        window.set_child(Some(&column));
        window.present();

        let group = bar
            .inner
            .buttons
            .first_child()
            .expect("group button")
            .downcast::<gtk4::MenuButton>()
            .expect("group menu button");
        assert_eq!(group.direction(), gtk4::ArrowType::Up);
        let popover = group.popover().expect("group popover");
        assert_eq!(popover.position(), gtk4::PositionType::Top);

        wait_until(
            "group button realized and laid out",
            || {
                window.is_realized()
                    && group.is_mapped()
                    && group
                        .compute_bounds(&window)
                        .is_some_and(|bounds| bounds.height() > 0.0)
            },
            || {
                format!(
                    "window realized={} mapped={} size={}x{}, group mapped={}",
                    window.is_realized(),
                    window.is_mapped(),
                    window.width(),
                    window.height(),
                    group.is_mapped()
                )
            },
        );

        group.popup();
        wait_until(
            "group popover mapped with content bounds",
            || {
                popover.is_mapped()
                    && popover.child().is_some_and(|content| {
                        content
                            .compute_bounds(&popover)
                            .is_some_and(|bounds| bounds.height() > 0.0)
                    })
            },
            || {
                format!(
                    "popover visible={} mapped={} surface={}",
                    popover.is_visible(),
                    popover.is_mapped(),
                    popover.surface().is_some()
                )
            },
        );

        let button_bounds = group.compute_bounds(&window).expect("button bounds");
        let surface = popover.surface().expect("popover surface");
        let popup = surface.downcast::<gdk::Popup>().expect("popup surface");
        let content = popover.child().expect("popover child");
        let content_bounds = content.compute_bounds(&popover).expect("content bounds");
        let (_, win_shift_y) = window.surface_transform();
        let (_, pop_shift_y) = popover.surface_transform();
        let bottom = f64::from(popup.position_y())
            + pop_shift_y
            + f64::from(content_bounds.y() + content_bounds.height());
        let button_top = win_shift_y + f64::from(button_bounds.y());
        let button_bottom = button_top + f64::from(button_bounds.height());
        assert_eq!(popup.rect_anchor(), gdk::Gravity::North);
        assert_eq!(popup.surface_anchor(), gdk::Gravity::South);
        // The anchors above are the placement GTK finally chose (a flipped popup reports its
        // flipped anchors), so they prove the popover opens upwards. `position_y` is relative to
        // the window only when the window manager put the window at the screen origin; on a real
        // desktop it is in screen coordinates, so compare geometry only in the window-relative case.
        if popup.position_y() < window.height() {
            assert!(
                bottom <= button_top + 12.0,
                "group popover bottom ({bottom}) should sit above button top ({button_top})"
            );
        }
        assert!(
            bottom < button_bottom,
            "group popover must not open downwards below the bar"
        );

        group.popdown();
        window.close();
    }

    #[test]
    #[ignore = "needs a GTK display"]
    fn gtk_library_only_commands_are_hidden_from_bar_and_restorable_from_list() {
        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let bar = QuickBar::new();
        let inner = &bar.inner;
        let mut hidden = command("Library only", "printf example");
        hidden.hidden_from_bar = true;
        let mut grouped = hidden.clone();
        grouped.name = "Group library only".into();
        inner.commands.borrow_mut().items = vec![
            Item::Command(hidden),
            Item::Command(command("Visible", "printf visible")),
            Item::Group(korterm_quick::Group {
                name: "Tools".into(),
                icon: None,
                commands: vec![grouped, command("Grouped", "printf grouped")],
            }),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(korterm_quick::FILE_NAME);
        inner.commands.borrow().save(&path).unwrap();
        *inner.path.borrow_mut() = Some(path.clone());
        let window = gtk4::Window::new();
        let area = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        area.append(&bar.widget);
        area.append(&gtk4::Label::new(Some("Terminal placeholder")));
        bar.widget.set_visible(false);
        window.set_child(Some(&area));
        window.set_default_size(700, 500);
        inner.list_popover.set_parent(&area);
        inner
            .list_popover
            .set_pointing_to(Some(&gdk::Rectangle::new(20, 460, 1, 1)));
        window.present();
        reload(inner);
        let visible = inner.buttons.first_child().unwrap();
        assert!(visible.is::<gtk4::Button>());
        let group = visible
            .next_sibling()
            .unwrap()
            .downcast::<gtk4::MenuButton>()
            .unwrap();
        let scroll = group
            .popover()
            .unwrap()
            .child()
            .and_downcast::<gtk4::ScrolledWindow>()
            .unwrap();
        let viewport = scroll.child().and_downcast::<gtk4::Viewport>().unwrap();
        let group_content = viewport.child().unwrap();
        let member = group_content.first_child().unwrap();
        assert!(member.is::<gtk4::Button>());
        assert!(member.next_sibling().is_none());
        prepare_list(inner);
        assert_eq!(inner.list_rows.borrow().len(), 4);
        inner.list_popover.popup();
        let pump = || {
            let until = std::time::Instant::now() + Duration::from_millis(100);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        pump();
        let row = inner.list.row_at_index(0).unwrap();
        let more = row
            .child()
            .unwrap()
            .last_child()
            .unwrap()
            .downcast::<gtk4::Button>()
            .unwrap();
        more.emit_clicked();
        pump();
        let menu = inner
            .list_popover
            .child()
            .unwrap()
            .last_child()
            .unwrap()
            .downcast::<gtk4::Popover>()
            .unwrap();
        assert_ne!(menu, inner.list_popover);
        assert!(menu.is_mapped());
        assert!(inner.list_popover.is_mapped());
        let mut child = menu.child().unwrap().first_child();
        let restore = loop {
            let widget = child.expect("restore action");
            if let Some(button) = widget.downcast_ref::<gtk4::Button>() {
                if button
                    .child()
                    .and_then(|row| row.last_child())
                    .and_downcast::<gtk4::Label>()
                    .is_some_and(|label| label.text() == text("Show on bar", "Вернуть на панель"))
                {
                    break button.clone();
                }
            }
            child = widget.next_sibling();
        };
        restore.emit_clicked();
        pump();
        assert!(
            inner.list_popover.is_mapped(),
            "a list action keeps the list open"
        );
        let saved = Commands::load(&path).unwrap();
        assert!(
            !saved
                .command_at(CommandLocation::Bar(0))
                .unwrap()
                .hidden_from_bar
        );
        assert!(
            saved
                .command_at(CommandLocation::Group {
                    group: 2,
                    command: 0
                })
                .unwrap()
                .hidden_from_bar
        );
        inner.list_popover.unparent();
        window.close();
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_command_list_context_menu_keeps_list_open_and_state() {
        gtk4::init().expect("GTK display");
        tabler_icons::init();
        fn settle() {
            let context = glib::MainContext::default();
            let until = std::time::Instant::now() + Duration::from_millis(150);
            while std::time::Instant::now() < until {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let bar = QuickBar::new();
        let inner = &bar.inner;
        inner.commands.borrow_mut().items = (0..30)
            .map(|index| {
                Item::Command(command(
                    &format!("Tool {index:02}"),
                    &format!("printf tool-{index:02}"),
                ))
            })
            .collect();
        let area = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let window = gtk4::Window::new();
        window.set_default_size(700, 500);
        window.set_child(Some(&area));
        inner.list_popover.set_parent(&area);
        inner
            .list_popover
            .set_pointing_to(Some(&gdk::Rectangle::new(20, 460, 1, 1)));
        window.present();
        settle();
        prepare_list(inner);
        inner.search.set_text("Tool");
        fill_list(inner);
        inner.list_popover.popup();
        settle();
        assert!(inner.list_popover.is_mapped());
        let adjustment = inner.list_scroll.vadjustment();
        adjustment.set_value(120.0);
        settle();
        let scroll_before = adjustment.value();
        assert!(scroll_before > 0.0, "the list must be scrolled");
        let (index, row) = inner
            .list_rows
            .borrow()
            .iter()
            .enumerate()
            .find_map(|(index, entry)| entry.row.is_mapped().then(|| (index, entry.row.clone())))
            .expect("a mapped row");
        let location = CommandLocation::Bar(index);
        let target = command(
            &format!("Tool {index:02}"),
            &format!("printf tool-{index:02}"),
        );
        list_command_menu(inner, &row, 12.0, 12.0, location, &target);
        settle();
        let menu = inner
            .list_popover
            .child()
            .unwrap()
            .last_child()
            .and_then(|widget| widget.downcast::<gtk4::Popover>().ok())
            .expect("the context menu is inside the list");
        assert_ne!(menu, inner.list_popover);
        assert!(inner.list_popover.is_autohide(), "the list owns the grab");
        assert!(
            !menu.is_autohide(),
            "the nested menu must not take the grab"
        );
        assert!(menu.is_mapped());
        assert!(
            inner.list_popover.is_mapped(),
            "right-click keeps the command list open"
        );
        assert_eq!(inner.search.text(), "Tool");
        assert_eq!(adjustment.value(), scroll_before);
        let content = inner.list_popover.child().unwrap();
        let preview = gtk4::Popover::new();
        preview.add_css_class("quick-preview-popup");
        preview.set_autohide(false);
        preview.set_parent(&content);
        preview.popup();
        settle();
        assert!(preview.is_mapped());
        assert!(close_list_context_menus(&content));
        settle();
        assert!(
            preview.is_mapped(),
            "hover previews must not be dismissed as context menus"
        );
        preview.popdown();
        preview.unparent();
        settle();
        assert!(menu.parent().is_none());
        assert!(inner.list_popover.is_mapped());
        assert_eq!(inner.search.text(), "Tool");
        assert_eq!(adjustment.value(), scroll_before);
        list_command_menu(inner, &row, 12.0, 12.0, location, &target);
        settle();
        let menu = inner
            .list_popover
            .child()
            .unwrap()
            .last_child()
            .and_then(|widget| widget.downcast::<gtk4::Popover>().ok())
            .expect("a reopened context menu");
        assert!(menu.is_mapped());
        inner.list_popover.popdown();
        settle();
        assert!(
            !menu.is_mapped(),
            "closing the list also closes its context menu"
        );
        assert!(
            menu.parent().is_none(),
            "closing the list unparents its context menu"
        );
        let content = inner.list_popover.child().unwrap();
        let mut child = content.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            assert!(
                !widget.is::<gtk4::Popover>(),
                "no stale context menu remains after closing the list"
            );
        }
        inner.list_popover.popup();
        settle();
        assert!(inner.list_popover.is_mapped());
        list_command_menu(inner, &row, 12.0, 12.0, location, &target);
        settle();
        let menu = content
            .last_child()
            .and_then(|widget| widget.downcast::<gtk4::Popover>().ok())
            .expect("context menu after reopening the list");
        assert!(menu.is_mapped());
        let mut child = menu.child().unwrap().first_child();
        let edit = loop {
            let widget = child.expect("edit action");
            if let Some(button) = widget.downcast_ref::<gtk4::Button>() {
                if button
                    .child()
                    .and_then(|row| row.last_child())
                    .and_downcast::<gtk4::Label>()
                    .is_some_and(|label| label.text() == text("Edit…", "Изменить…"))
                {
                    break button.clone();
                }
            }
            child = widget.next_sibling();
        };
        edit.emit_clicked();
        settle();
        assert!(
            !inner.list_popover.is_mapped(),
            "a dialog action closes the list before opening its dialog"
        );
        assert!(!menu.is_mapped());
        assert!(menu.parent().is_none());
        inner.list_popover.popup();
        settle();
        list_command_menu(inner, &row, 12.0, 12.0, location, &target);
        settle();
        let menu = content
            .last_child()
            .and_then(|widget| widget.downcast::<gtk4::Popover>().ok())
            .expect("context menu for Run");
        assert!(menu.is_mapped());
        let mut child = menu.child().unwrap().first_child();
        let run = loop {
            let widget = child.expect("run action");
            if let Some(button) = widget.downcast_ref::<gtk4::Button>() {
                if button
                    .child()
                    .and_then(|row| row.last_child())
                    .and_downcast::<gtk4::Label>()
                    .is_some_and(|label| label.text() == text("Run", "Запустить"))
                {
                    break button.clone();
                }
            }
            child = widget.next_sibling();
        };
        run.emit_clicked();
        settle();
        assert!(!inner.list_popover.is_mapped(), "Run closes the list");
        assert!(!menu.is_mapped());
        assert!(menu.parent().is_none());
        inner.list_popover.unparent();
        window.close();
    }

    #[test]
    fn command_tooltip_starts_with_its_full_name() {
        let command = command("A complete and descriptive command name", "printf short");
        let (name, body, hint) = tooltip_parts(&command);
        assert_eq!(name, command.name);
        assert_eq!(body, "printf short");
        assert!(hint.contains("Click to type"));
    }

    #[test]
    fn indexed_search_keeps_name_and_text_separate() {
        assert_eq!(normalized_query("  ПРИВЕТ \t"), "привет");
        assert!(indexed_match(
            "привет",
            "different",
            &normalized_query(" ПРИВЕТ ")
        ));
        assert!(indexed_match("name", "some value", "value"));
        assert!(!indexed_match("abc", "def", "c d"));
        assert!(indexed_match("name", "text", ""));
    }

    #[test]
    fn bar_buttons_have_the_outline_and_explicit_height_of_a_tab() {
        let rule = |marker: &str| {
            let start = STYLE.find(marker).unwrap_or_else(|| panic!("{marker}"));
            let open = start + STYLE[start..].find('{').unwrap();
            let end = open + STYLE[open..].find('}').unwrap();
            &STYLE[open..end]
        };
        let bar = rule(".quick-bar .quick-bar-button {");
        // The outline of a tab (`session-tab-group` in chrome.rs).
        assert!(bar.contains("border: 1px solid #68758a;"));
        assert!(bar.contains("border-radius: 8px;"));
        // The size of a tab's title.
        assert!(bar.contains("font-size: 0.85em;"));
        assert!(bar.contains("min-height: 28px;"));
        assert!(bar.contains("padding: 0 8px;"));
        // A command inside a group's popover keeps the compact chip.
        let chip = rule(".quick-command:not(.quick-bar-button) {");
        assert!(chip.contains("min-height: 22px;"));
        assert!(chip.contains("padding: 1px 8px;"));
        assert!(chip.contains("border: 1px solid #4c566a;"));
        assert!(chip.contains("font-size: 0.9em;"));
    }

    #[test]
    #[ignore = "requires a GTK display; run separately under xvfb-run"]
    fn gtk_command_in_bar_shows_hover_preview_without_running() {
        gtk4::init().unwrap();
        tabler_icons::init();
        let bar = QuickBar::new();
        let command = command("Hover <command>", "printf '<b>&</b>'");
        let (name, body, hint) = tooltip_parts(&command);
        let expected = format!("{name}\n\n{body}\n\n{hint}");
        let button = command_button(&bar.inner, CommandLocation::Bar(0), command, None, None);
        let window = gtk4::Window::new();
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        row.append(&button);
        window.set_child(Some(&row));
        window.set_default_size(1200, 800);
        window.present();
        let pump = |millis| {
            let until = std::time::Instant::now() + Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
            let context = glib::MainContext::default();
            let timeout = Duration::from_secs(5);
            let deadline = std::time::Instant::now() + timeout;
            loop {
                if ready() {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out after {timeout:?} waiting for {what}"
                );
                if context.pending() {
                    context.iteration(false);
                } else {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
        wait_until("command button mapped", || {
            button.is_mapped() && window.surface().is_some()
        });
        if let Some((x, y, _)) = window.surface().and_then(|surface| {
            surface.device_position(&surface.display().default_seat()?.pointer()?)
        }) {
            let (shift_x, shift_y) = window.surface_transform();
            row.set_halign(if x - shift_x < 600.0 {
                gtk4::Align::End
            } else {
                gtk4::Align::Start
            });
            row.set_valign(if y - shift_y < 400.0 {
                gtk4::Align::End
            } else {
                gtk4::Align::Start
            });
            pump(80);
        }
        let controllers = button.observe_controllers();
        let motion = (0..controllers.n_items())
            .filter_map(|i| {
                controllers
                    .item(i)?
                    .downcast::<gtk4::EventControllerMotion>()
                    .ok()
            })
            .next_back()
            .unwrap();
        motion.emit_by_name::<()>("enter", &[&0.0f64, &0.0f64]);
        wait_until("hover preview popup", || {
            button
                .last_child()
                .is_some_and(|child| child.is::<gtk4::Popover>() && child.is_mapped())
        });
        let popup = button
            .last_child()
            .unwrap()
            .downcast::<gtk4::Popover>()
            .unwrap();
        assert!(popup.is_mapped());
        assert_eq!(
            popup
                .child()
                .unwrap()
                .downcast::<gtk4::Label>()
                .unwrap()
                .text(),
            expected
        );
        let motion_weak = motion.downgrade();
        popup.connect_closed(move |_| {
            if let Some(motion) = motion_weak.upgrade() {
                motion.emit_by_name::<()>("leave", &[]);
            }
        });
        button.set_visible(false);
        assert!(popup.parent().is_some());
        pump(250);
        assert!(popup.parent().is_none());
        window.close();
    }

    /// Run alone on the test desktop, in its own process.
    #[test]
    #[ignore = "requires a GTK display; run separately on the test VM"]
    fn gtk_bar_buttons_are_as_tall_as_a_terminal_tab() {
        fn placement() -> crate::chrome::RowPlacement {
            crate::chrome::RowPlacement {
                session: 0,
                indices: vec![0],
                boundaries: vec![(0, 1)],
                stacks: vec![None],
                counts: vec![1],
                level: None,
                group: 0,
                focused: true,
                titles: vec!["Tab".into()],
                accents: vec![None],
                playback: vec![None],
                splits: vec![crate::chrome::TabSplit::None],
                active: 0,
                x: 0.0,
                y: 0.0,
                width: 700.0,
                height: f64::from(crate::chrome::tab_row_height(0.0)),
            }
        }
        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let context = glib::MainContext::default();
        let pump = |millis: u64| {
            let until = std::time::Instant::now() + Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            while context.pending() {
                context.iteration(false);
            }
        };
        // GTK lays the first window of a process out before the desktop theme has taken
        // effect, and a loop that is pumped by hand never asks for a second pass. A window
        // that is opened and closed first lets the window under test get its final sizes.
        let warm_up = gtk4::Window::new();
        warm_up.present();
        pump(150);
        warm_up.close();

        let chrome = crate::chrome::Chrome::new();
        chrome.rows_layer.set_child(Some(&gtk4::DrawingArea::new()));
        chrome.rows_layer.set_hexpand(true);
        chrome.rows_layer.set_vexpand(true);
        let bar = QuickBar::new();
        *bar.inner.commands.borrow_mut() = Commands {
            items: vec![
                Item::Command(command("Plain", "echo plain")),
                Item::Command(Command {
                    icon: Some("terminal-2".into()),
                    ..command("Icon", "echo icon")
                }),
                Item::Group(korterm_quick::Group {
                    name: "Group".into(),
                    icon: None,
                    commands: vec![command("Inside", "echo inside")],
                }),
            ],
        };
        rebuild(&bar.inner);
        bar.set_enabled(true);
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        column.append(&chrome.rows_layer);
        column.append(&bar.widget);
        let window = gtk4::Window::new();
        window.set_default_size(700, 300);
        window.set_child(Some(&column));
        chrome.set_rows(vec![placement()], crate::chrome::TabActions::inert());
        window.present();
        pump(400);

        let tab = chrome.first_tab().expect("a tab on screen");
        assert!(tab.has_css_class("tab-active"));
        let tab_height = tab.height();
        assert!(tab_height >= 26, "the height of a tab: {tab_height}");
        let mut heights = vec![("list button", bar.inner.list_button.height())];
        let mut child = bar.inner.buttons.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.has_css_class("quick-bar-button") {
                let what = if widget.has_css_class("quick-group") {
                    "group"
                } else {
                    "command"
                };
                heights.push((what, widget.height()));
            }
        }
        assert_eq!(
            heights.len(),
            4,
            "the list button, two commands and a group"
        );
        for (what, height) in heights {
            assert_eq!(height, tab_height, "{what} must be as tall as a tab");
        }

        // The class that the style of the active tab follows agrees with the title's state.
        chrome.mark_focus(1);
        assert!(!chrome
            .first_tab()
            .expect("the tab")
            .has_css_class("tab-active"));
        chrome.mark_focus(0);
        assert!(chrome
            .first_tab()
            .expect("the tab")
            .has_css_class("tab-active"));
        window.close();
    }

    #[test]
    #[ignore = "requires a GTK display; run separately under xvfb-run"]
    fn gtk_cached_list_reuses_rows_and_keeps_filtered_locations_correct() {
        gtk4::init().expect("GTK display");
        tabler_icons::init();
        let bar = QuickBar::new();
        let inner = &bar.inner;
        inner.commands.borrow_mut().items = vec![
            Item::Command(command("First", "first text")),
            Item::Group(korterm_quick::Group {
                name: "Group".into(),
                icon: None,
                commands: vec![command("Group target", "unique-token")],
            }),
            Item::Command(command("Last", "last text")),
        ];
        prepare_list(inner);
        let rows: Vec<_> = inner
            .list_rows
            .borrow()
            .iter()
            .map(|entry| entry.row.clone())
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            selected_list_command(inner).unwrap().0,
            CommandLocation::Bar(0)
        );
        move_list_selection(inner, 1);
        assert_eq!(
            selected_list_command(inner).unwrap().0,
            CommandLocation::Group {
                group: 1,
                command: 0
            }
        );
        move_list_selection(inner, 1);
        assert_eq!(
            selected_list_command(inner).unwrap().0,
            CommandLocation::Bar(2)
        );
        move_list_selection(inner, -1);
        assert_eq!(
            selected_list_command(inner).unwrap().0,
            CommandLocation::Group {
                group: 1,
                command: 0
            }
        );
        inner.search.set_text("text");
        move_list_selection(inner, 1); // Flushes the search and skips the filtered group row.
        assert_eq!(
            selected_list_command(inner).unwrap().0,
            CommandLocation::Bar(2)
        );
        fill_list(inner); // A delayed search-changed must not reset the keyboard selection.
        assert_eq!(
            selected_list_command(inner).unwrap().0,
            CommandLocation::Bar(2)
        );
        prepare_list(inner);
        assert_eq!(inner.list.row_at_index(0).unwrap(), rows[0]);
        inner.search.set_text(" UNIQUE-token ");
        fill_list(inner);
        assert_eq!(
            inner.listed.borrow().as_slice(),
            &[CommandLocation::Group {
                group: 1,
                command: 0
            }]
        );
        assert!(cached_row_command(inner, 0).is_none());
        assert_eq!(
            cached_row_command(inner, 1).unwrap().0,
            CommandLocation::Group {
                group: 1,
                command: 0
            }
        );
        assert_eq!(inner.list.row_at_index(1).unwrap(), rows[1]);
        fill_list(inner); // Identical delayed SearchEntry signal must be a cache hit.
        assert_eq!(inner.list.row_at_index(1).unwrap(), rows[1]);
        inner.search.set_text("no match anywhere");
        fill_list(inner);
        assert!(inner.listed.borrow().is_empty());
        assert!(selected_list_command(inner).is_none());
        move_list_selection(inner, 1);
        assert!(selected_list_command(inner).is_none());
        assert!(cached_row_command(inner, 1).is_none());
        assert!(
            inner.list.row_at_index(3).is_none(),
            "empty placeholder is not an activatable row"
        );
        prepare_list(inner);
        assert_eq!(inner.listed.borrow().len(), 3);
        for (index, original) in rows.iter().enumerate() {
            assert_eq!(&inner.list.row_at_index(index as i32).unwrap(), original);
        }
        *inner.active_drag.borrow_mut() = session("cache-drag");
        inner.search.set_text("First");
        fill_list(inner);
        inner.search.set_text("Last");
        fill_list(inner);
        assert!(inner.list_needed.get());
        assert_eq!(
            inner.listed.borrow().len(),
            3,
            "filter stays unchanged during drag"
        );
        finish_drag(inner, "cache-drag");
        fill_list(inner);
        assert_eq!(inner.listed.borrow().as_slice(), &[CommandLocation::Bar(2)]);
        assert_eq!(inner.list.row_at_index(2).unwrap(), rows[2]);

        // A changed snapshot replaces handlers and recomputes every location.
        inner
            .commands
            .borrow_mut()
            .items
            .insert(0, Item::Command(command("Inserted", "new")));
        inner.list_dirty.set(true);
        prepare_list(inner);
        assert_eq!(inner.list_rows.borrow().len(), 4);
        assert_ne!(inner.list.row_at_index(0).unwrap(), rows[0]);
        inner.search.set_text("unique-token");
        fill_list(inner);
        assert_eq!(
            cached_row_command(inner, 2).unwrap().0,
            CommandLocation::Group {
                group: 2,
                command: 0
            }
        );

        // Group images keep a folder fallback and use the shared icon size.
        for (icon, expected) in [
            (None, "korkit-tabler-folder-symbolic"),
            (Some("server"), "korkit-tabler-server-symbolic"),
            (Some("unknown-icon"), "korkit-tabler-folder-symbolic"),
        ] {
            let group = korterm_quick::Group {
                name: "Full group name".into(),
                icon: icon.map(str::to_string),
                commands: Vec::new(),
            };
            let button = group_button(inner, 0, &group, Vec::new());
            let row = button.child().unwrap().downcast::<gtk4::Box>().unwrap();
            let image = row
                .first_child()
                .unwrap()
                .downcast::<gtk4::Image>()
                .unwrap();
            assert_eq!(image.icon_name().as_deref(), Some(expected));
            assert_eq!(
                row.last_child()
                    .unwrap()
                    .downcast::<gtk4::Image>()
                    .unwrap()
                    .icon_name()
                    .as_deref(),
                Some("korkit-tabler-chevron-up-symbolic")
            );
            assert!(gtk4::IconTheme::for_display(&WidgetExt::display(&button))
                .has_icon("korkit-tabler-chevron-up-symbolic"));
            assert_eq!(button.direction(), gtk4::ArrowType::Up);
            assert_eq!(
                button.popover().unwrap().position(),
                gtk4::PositionType::Top
            );
            // The group name is shown by the hover preview, not by a native tooltip.
            assert!(button.tooltip_text().is_none());
            let scroll = button
                .popover()
                .unwrap()
                .child()
                .unwrap()
                .downcast::<gtk4::ScrolledWindow>()
                .unwrap();
            assert_eq!(scroll.max_content_height(), 420);
        }
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_command_list_keeps_custom_size_when_reopened() {
        fn wait(what: &str, mut ready: impl FnMut() -> bool, diagnostics: impl Fn() -> String) {
            let context = glib::MainContext::default();
            let timeout = Duration::from_secs(5);
            let deadline = std::time::Instant::now() + timeout;
            loop {
                if ready() {
                    return;
                }
                if std::time::Instant::now() >= deadline {
                    panic!(
                        "timed out after {timeout:?} waiting for {what}; {}",
                        diagnostics()
                    );
                }
                if context.pending() {
                    context.iteration(false);
                } else {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
        gtk4::init().unwrap();
        tabler_icons::init();
        let bar = QuickBar::new();
        let inner = &bar.inner;
        let parent = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let window = gtk4::Window::new();
        window.set_default_size(700, 500);
        window.set_child(Some(&parent));
        inner.list_popover.set_parent(&parent);
        inner
            .list_popover
            .set_pointing_to(Some(&gdk::Rectangle::new(300, 400, 1, 1)));
        window.present();
        inner.list_popover.popup();
        // `list_size_controls` limits the spin buttons to window.width() - 32 and
        // window.height() - 100, so wait until the realized window can fit 300x210 and the
        // popover is mapped instead of racing the allocation with a fixed sleep.
        wait(
            "realized usable window allocation",
            || {
                inner.list_popover.is_mapped()
                    && window.is_realized()
                    && window.is_mapped()
                    && window.width() >= 300 + 32
                    && window.height() >= 210 + 100
            },
            || {
                format!(
                    "window={}x{} realized={} mapped={}, popover mapped={}, list_scroll={}x{}",
                    window.width(),
                    window.height(),
                    window.is_realized(),
                    window.is_mapped(),
                    inner.list_popover.is_mapped(),
                    inner.list_scroll.width(),
                    inner.list_scroll.height(),
                )
            },
        );
        let header = inner.list_popover.child().unwrap().first_child().unwrap();
        let button = header
            .last_child()
            .unwrap()
            .downcast::<gtk4::Button>()
            .unwrap();
        let controls = header
            .next_sibling()
            .unwrap()
            .downcast::<gtk4::Box>()
            .unwrap();
        let diagnostics = || {
            format!(
                "window={}x{} realized={} mapped={}, popover mapped={}, controls visible={} mapped={}, list_scroll={}x{} (request {} min-height {})",
                window.width(),
                window.height(),
                window.is_realized(),
                window.is_mapped(),
                inner.list_popover.is_mapped(),
                controls.is_visible(),
                controls.is_mapped(),
                inner.list_scroll.width(),
                inner.list_scroll.height(),
                inner.list_scroll.width_request(),
                inner.list_scroll.min_content_height(),
            )
        };
        assert!(!controls.is_visible());
        button.emit_clicked();
        assert!(controls.is_visible());
        let dimensions = controls
            .first_child()
            .unwrap()
            .downcast::<gtk4::Grid>()
            .unwrap();
        for (row, value) in [(0, 300.0), (1, 210.0)] {
            dimensions
                .child_at(1, row)
                .unwrap()
                .downcast::<gtk4::SpinButton>()
                .unwrap()
                .set_value(value);
        }
        controls
            .last_child()
            .unwrap()
            .downcast::<gtk4::Button>()
            .unwrap()
            .emit_clicked();
        wait(
            "command list allocation 300x210",
            || {
                inner.list_scroll.is_mapped()
                    && inner.list_scroll.width() == 300
                    && inner.list_scroll.height() == 210
            },
            diagnostics,
        );
        let grown = (inner.list_scroll.width(), inner.list_scroll.height());
        assert_eq!(grown, (300, 210));
        button.emit_clicked();
        wait(
            "size controls mapped",
            || controls.is_visible() && controls.is_mapped(),
            diagnostics,
        );
        assert_eq!(inner.list_scroll.width(), 300);
        button.emit_clicked();
        inner.list_popover.popdown();
        inner.list_popover.popup();
        wait(
            "reopened command list at 300x210",
            || {
                inner.list_popover.is_mapped()
                    && inner.list_scroll.is_mapped()
                    && (inner.list_scroll.width(), inner.list_scroll.height()) == grown
            },
            diagnostics,
        );
        assert_eq!(
            (inner.list_scroll.width(), inner.list_scroll.height()),
            grown
        );
        inner.list_popover.unparent();
        window.close();
    }

    #[test]
    #[ignore = "requires a GTK display; run separately under xvfb-run"]
    fn gtk_first_list_open_and_drag_grab_release_preserve_rows() {
        gtk4::init().expect("GTK display");
        tabler_icons::init();
        fn settle() {
            let context = glib::MainContext::default();
            let until = std::time::Instant::now() + Duration::from_millis(150);
            while std::time::Instant::now() < until {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let bar = QuickBar::new();
        let inner = &bar.inner;
        inner.commands.borrow_mut().items = vec![Item::Command(command("Example", "true"))];
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let area = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        area.set_vexpand(true);
        root.append(&area);
        root.append(&inner.widget);
        inner.widget.set_visible(true);
        let window = gtk4::Window::new();
        window.set_default_size(640, 480);
        window.set_child(Some(&root));
        inner.list_popover.set_parent(&area);
        window.present();
        settle();
        assert!(inner.list.row_at_index(0).is_none());
        prepare_list(inner);
        let row = inner
            .list
            .row_at_index(0)
            .expect("rows exist before mapping");
        inner
            .list_popover
            .set_pointing_to(Some(&gdk::Rectangle::new(10, 300, 1, 1)));
        inner.list_popover.popup();
        settle();
        assert!(inner.list_popover.is_mapped(), "first opening stays mapped");
        assert!(row.is_mapped());
        *inner.active_drag.borrow_mut() = Some(ActiveDrag {
            token: "list-drag".into(),
            item: DraggedItem::Command {
                location: CommandLocation::Bar(0),
                command: command("Example", "true"),
            },
            queued: false,
            owner: Some(inner.list_popover.downgrade()),
            source: None,
        });
        release_source_drag_grab(inner, "stale-drag".into());
        settle();
        assert!(
            inner.list_popover.is_mapped(),
            "stale callbacks cannot close the list"
        );
        release_source_drag_grab(inner, "list-drag".into());
        settle();
        assert!(
            !inner.list_popover.is_mapped(),
            "source grab must be released"
        );
        assert_eq!(inner.list.row_at_index(0).unwrap(), row);
        assert!(
            inner.active_drag.borrow().is_some(),
            "closing preserves the drag session"
        );
        assert!(row
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .any(|controller| controller.is::<gtk4::DragSource>()));
        finish_drag(inner, "list-drag");

        // Group command popovers hold the same modal grab as the all-commands list.
        let group_popover = gtk4::Popover::new();
        group_popover.set_autohide(true);
        group_popover.set_parent(&area);
        group_popover.set_pointing_to(Some(&gdk::Rectangle::new(100, 300, 1, 1)));
        let source = gtk4::Button::with_label("Group command");
        let dragged = DraggedItem::Command {
            location: CommandLocation::Group {
                group: 0,
                command: 0,
            },
            command: command("Example", "true"),
        };
        make_draggable(inner, &source, dragged.clone(), Some(&group_popover));
        group_popover.set_child(Some(&source));
        group_popover.popup();
        settle();
        assert!(group_popover.is_mapped());
        *inner.active_drag.borrow_mut() = Some(ActiveDrag {
            token: "group-drag".into(),
            item: dragged,
            queued: false,
            owner: Some(group_popover.downgrade()),
            source: None,
        });
        release_source_drag_grab(inner, "list-drag".into());
        settle();
        assert!(
            group_popover.is_mapped(),
            "old list callback cannot close a new group drag"
        );
        release_source_drag_grab(inner, "group-drag".into());
        settle();
        assert!(
            !group_popover.is_mapped(),
            "group source grab must also be released"
        );
        assert_eq!(group_popover.child().unwrap(), source);
        assert!(inner.active_drag.borrow().is_some());
        assert!(claim_drop(&mut inner.active_drag.borrow_mut(), "group-drag").is_some());
        assert!(claim_drop(&mut inner.active_drag.borrow_mut(), "group-drag").is_none());
        finish_drag(inner, "group-drag");

        *inner.active_drag.borrow_mut() = session("escape-drag");
        inner.suppress_activation.set(true);
        assert!(!cancel_drag_on_escape(inner, gdk::Key::F3));
        assert!(inner.active_drag.borrow().is_some());
        assert!(cancel_drag_on_escape(inner, gdk::Key::Escape));
        assert!(inner.active_drag.borrow().is_none());
        assert!(inner.suppress_activation.get());
        assert!(claim_drop(&mut inner.active_drag.borrow_mut(), "escape-drag").is_none());
        assert!(!cancel_drag_on_escape(inner, gdk::Key::Escape));

        *inner.active_drag.borrow_mut() = session("accepted-drop");
        assert!(claim_drop(&mut inner.active_drag.borrow_mut(), "accepted-drop").is_some());
        assert!(!cancel_drag_on_escape(inner, gdk::Key::Escape));
        finish_drag(inner, "accepted-drop");
        group_popover.unparent();
        inner.list_popover.unparent();
        window.destroy();
        settle();
    }

    // Signal emission exercises GTK's real first-wins accumulators, not GDK pointer routing.
    #[test]
    #[ignore = "requires a GTK display; run under xvfb-run"]
    fn gtk_drop_handlers_reach_markers_and_type_checks() {
        gtk4::init().expect("GTK display");
        fn target(widget: &impl IsA<gtk4::Widget>) -> gtk4::DropTarget {
            widget
                .as_ref()
                .observe_controllers()
                .iter::<glib::Object>()
                .filter_map(Result::ok)
                .find_map(|controller| controller.downcast::<gtk4::DropTarget>().ok())
                .expect("drop target")
        }
        fn motion(target: &gtk4::DropTarget, signal: &str, x: f64, y: f64) -> gdk::DragAction {
            target.emit_by_name(signal, &[&x, &y])
        }
        let bar = QuickBar::new();
        let inner = &bar.inner;
        *inner.active_drag.borrow_mut() = session("local");
        let item = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        accept_top_level_drop(inner, &item, DropDestination::End);
        let drop = target(&item);
        assert!(drop.value().is_none());
        assert!(!drop.is_preload());
        assert_eq!(motion(&drop, "enter", 0.0, 0.0), gdk::DragAction::MOVE);
        assert!(item.has_css_class("quick-drop-after-horizontal"));
        drop.emit_by_name::<()>("leave", &[]);
        assert!(!item.has_css_class("quick-drop-after-horizontal"));
        assert_eq!(motion(&drop, "motion", 0.0, 0.0), gdk::DragAction::MOVE);
        assert!(item.has_css_class("quick-drop-after-horizontal"));

        let row = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        accept_group_drop(
            inner,
            &row,
            GroupDropDestination::End { name: "g".into() },
            true,
        );
        let drop = target(&row);
        // A group cannot be nested inside another group: the real handler must decide.
        assert_eq!(motion(&drop, "enter", 0.0, 0.0), gdk::DragAction::empty());
        assert!(!row.has_css_class("quick-drop-into"));
        inner.active_drag.borrow_mut().as_mut().unwrap().item = DraggedItem::Command {
            location: CommandLocation::Bar(0),
            command: command("a", "true"),
        };
        assert_eq!(motion(&drop, "motion", 0.0, 0.0), gdk::DragAction::MOVE);
        assert!(row.has_css_class("quick-drop-into"));

        let button = gtk4::MenuButton::new();
        accept_group_button_drop(inner, &button, "g".into());
        let drop = target(&button);
        assert_eq!(motion(&drop, "enter", 0.5, 0.0), gdk::DragAction::MOVE);
        assert!(button.has_css_class("quick-drop-into"));
        assert_eq!(motion(&drop, "motion", 0.0, 0.0), gdk::DragAction::MOVE);
        assert!(button.has_css_class("quick-drop-before-horizontal"));
        assert!(!button.has_css_class("quick-drop-into"));

        let viewport = target(&inner.scroll);
        assert_eq!(viewport.propagation_phase(), gtk4::PropagationPhase::Bubble);
        assert_eq!(motion(&viewport, "motion", 0.0, 0.0), gdk::DragAction::MOVE);
        assert!(inner.buttons.has_css_class("quick-drop-after-horizontal"));
        finish_drag(inner, "local");
        assert!(!inner.buttons.has_css_class("quick-drop-after-horizontal"));
        assert_eq!(
            motion(&viewport, "motion", 0.0, 0.0),
            gdk::DragAction::empty()
        );

        let drop = target(&item);
        let payload = glib::BoxedValue("local".to_value());
        assert!(!drop.emit_by_name::<bool>("drop", &[&payload, &0.0_f64, &0.0_f64]));
        *inner.active_drag.borrow_mut() = session("local");
        let foreign = glib::BoxedValue("foreign".to_value());
        assert!(!drop.emit_by_name::<bool>("drop", &[&foreign, &0.0_f64, &0.0_f64]));
        assert!(drop.emit_by_name::<bool>("drop", &[&payload, &0.0_f64, &0.0_f64]));
        assert!(inner.active_drag.borrow().as_ref().unwrap().queued);
        assert!(!drop.emit_by_name::<bool>("drop", &[&payload, &0.0_f64, &0.0_f64]));
        finish_drag(inner, "local");
        // Do not dispatch the queued persistence callback: this test has no command file.
        // It holds only a Weak<Inner>, so it becomes inert when the bar is dropped.
    }

    #[test]
    fn search_looks_at_the_name_and_the_text() {
        let c = command("Disk usage", "df -h\n");
        assert!(matches(&c, ""));
        assert!(matches(&c, "disk"));
        assert!(matches(&c, "DF"));
        assert!(!matches(&c, "uptime"));
    }

    #[test]
    fn tooltip_says_what_a_click_does() {
        assert!(tooltip_parts(&command("a", "ls\n"))
            .2
            .contains("Click to run"));
        assert!(tooltip_parts(&command("a", "ls")).2.contains("no Enter"));
    }

    fn session(token: &str) -> Option<ActiveDrag> {
        Some(ActiveDrag {
            token: token.into(),
            item: DraggedItem::Group {
                name: "test".into(),
            },
            queued: false,
            owner: None,
            source: None,
        })
    }

    #[test]
    fn drop_token_is_local_and_claimed_exactly_once() {
        let mut active = session("one");
        assert!(claim_drop(&mut active, "foreign").is_none());
        assert!(!active.as_ref().unwrap().queued);
        assert!(claim_drop(&mut active, "one").is_some());
        assert!(claim_drop(&mut active, "one").is_none());
        // A claimed drop remains busy until actual drag completion.
        assert!(active.is_some());
    }

    #[test]
    fn finish_is_idempotent_and_cannot_finish_a_later_drag() {
        let mut active = session("one");
        assert!(finish_session(&mut active, "one"));
        assert!(!finish_session(&mut active, "one"));
        active = session("two");
        assert!(!finish_session(&mut active, "one"));
        assert_eq!(active.as_ref().unwrap().token, "two");
        assert!(finish_session(&mut active, "two"));
    }

    #[test]
    fn unstarted_payload_has_no_active_session_or_drop() {
        let mut active = None;
        assert!(claim_drop(&mut active, "prepared-only").is_none());
        assert!(!finish_session(&mut active, "prepared-only"));
    }

    #[test]
    fn group_center_and_side_slots_do_not_overlap() {
        assert!(!group_center(0.0, 100));
        assert!(!group_center(24.9, 100));
        assert!(group_center(25.0, 100));
        assert!(group_center(50.0, 100));
        assert!(!group_center(75.0, 100));
        assert!(!group_center(100.0, 100));
    }

    #[test]
    fn autoscroll_uses_logical_viewport_edges_and_stops_outside() {
        assert_eq!(edge_direction(1.0, 10.0, 200.0, 30.0), -1);
        assert_eq!(edge_direction(100.0, 10.0, 200.0, 30.0), 0);
        assert_eq!(edge_direction(199.0, 10.0, 200.0, 30.0), 1);
        assert_eq!(edge_direction(-1.0, 10.0, 200.0, 30.0), 0);
        assert_eq!(edge_direction(201.0, 10.0, 200.0, 30.0), 0);
        assert_eq!(edge_direction(1.0, 31.0, 200.0, 30.0), 0);
        assert_eq!(edge_direction(1.0, -1.0, 200.0, 30.0), 0);
        assert_eq!(edge_direction(1.0, 1.0, 0.0, 30.0), 0);
        assert_eq!(edge_direction(f64::NAN, 10.0, 200.0, 30.0), 0);
        assert_eq!(edge_direction(10.0, 10.0, 20.0, 30.0), 0);
    }

    #[test]
    fn insertion_slots_cover_leading_space_gaps_and_tail() {
        assert_eq!(slot_relation(-5.0, 10.0, 20.0), Some(false));
        assert_eq!(slot_relation(10.0, 10.0, 20.0), Some(false));
        assert_eq!(slot_relation(20.0, 10.0, 20.0), Some(true));
        assert_eq!(slot_relation(29.0, 10.0, 20.0), Some(true));
        // A gap is the slot before the next item, not a dead zone.
        assert_eq!(slot_relation(35.0, 10.0, 20.0), None);
        assert_eq!(slot_relation(35.0, 40.0, 20.0), Some(false));
        assert_eq!(slot_relation(61.0, 40.0, 20.0), None);
        // Content coordinate transforms, not device scale, determine the relation.
        assert_eq!(slot_relation(5.0, -5.0, 20.0), Some(true));
    }

    #[test]
    fn default_examples_use_bundled_icons() {
        for russian in [false, true] {
            let defaults = Commands::defaults(russian);
            for item in &defaults.items {
                match item {
                    Item::Command(cmd) => {
                        let icon = cmd.icon.as_deref().expect("default command icon");
                        assert!(
                            tabler_icons::contains(icon),
                            "missing bundled icon {icon:?} for command {:?}",
                            cmd.name
                        );
                    }
                    Item::Group(group) => {
                        let icon = group.icon.as_deref().expect("default group icon");
                        assert!(
                            tabler_icons::contains(icon),
                            "missing bundled icon {icon:?} for group {:?}",
                            group.name
                        );
                        for cmd in &group.commands {
                            let icon = cmd.icon.as_deref().expect("default group command icon");
                            assert!(
                                tabler_icons::contains(icon),
                                "missing bundled icon {icon:?} for command {:?}",
                                cmd.name
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_default_examples_icons_exist_and_render_on_quick_bar() {
        gtk4::init().expect("GTK display");
        tabler_icons::init();

        fn find_first_image(widget: &gtk4::Widget) -> Option<gtk4::Image> {
            if let Ok(image) = widget.clone().downcast::<gtk4::Image>() {
                return Some(image);
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                if let Some(image) = find_first_image(&current) {
                    return Some(image);
                }
                child = current.next_sibling();
            }
            None
        }

        for russian in [false, true] {
            let defaults = Commands::defaults(russian);
            let bar = QuickBar::new();
            *bar.inner.commands.borrow_mut() = defaults.clone();
            bar.inner.list_dirty.set(true);
            rebuild(&bar.inner);
            bar.set_enabled(true);
            ensure_list_rows(&bar.inner);

            let mut rendered_groups = Vec::new();
            let mut rendered_commands = Vec::new();
            let mut child = bar.inner.buttons.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if widget.has_css_class("quick-bar-button") {
                    let image = find_first_image(&widget).expect("bar button icon");
                    let icon_name = image
                        .icon_name()
                        .expect("expected named icon on bar button")
                        .to_string();
                    if widget.has_css_class("quick-group") {
                        fn collect_command_icons(widget: &gtk4::Widget, icons: &mut Vec<String>) {
                            if widget.has_css_class("quick-command") {
                                if let Some(img) = find_first_image(widget) {
                                    icons.push(img.icon_name().unwrap().to_string());
                                }
                                return;
                            }
                            let mut child = widget.first_child();
                            while let Some(current) = child {
                                collect_command_icons(&current, icons);
                                child = current.next_sibling();
                            }
                        }

                        let menu_btn = widget.downcast::<gtk4::MenuButton>().unwrap();
                        let popover = menu_btn.popover().expect("group popover");
                        let pop_child = popover.child().expect("popover box");
                        let mut member_icons = Vec::new();
                        collect_command_icons(&pop_child, &mut member_icons);
                        rendered_groups.push((icon_name, member_icons));
                    } else {
                        rendered_commands.push(icon_name);
                    }
                }
            }

            let expected_groups: Vec<_> = defaults
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Group(group) => Some((
                        format!("korkit-tabler-{}-symbolic", group.icon.as_deref().unwrap()),
                        group
                            .commands
                            .iter()
                            .map(|cmd| {
                                format!("korkit-tabler-{}-symbolic", cmd.icon.as_deref().unwrap())
                            })
                            .collect::<Vec<_>>(),
                    )),
                    Item::Command(_) => None,
                })
                .collect();
            let expected_commands: Vec<_> = defaults
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Command(cmd) => Some(format!(
                        "korkit-tabler-{}-symbolic",
                        cmd.icon.as_deref().unwrap()
                    )),
                    Item::Group(_) => None,
                })
                .collect();

            assert_eq!(rendered_groups, expected_groups);
            assert_eq!(rendered_commands, expected_commands);
            assert_eq!(bar.inner.list_rows.borrow().len(), 12);
        }
    }
}
