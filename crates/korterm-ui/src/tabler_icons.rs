//! KorTerm icon roles, custom session icon resource, and picker backed by `kor_ui::icons`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

pub use kor_ui::icons::{contains, named_image, set_interface_scale, themed_name};

const CUSTOM_RESOURCE_PATH: &str = "/me/r4ven/KorTerm/icons";
#[cfg(test)]
const CUSTOM_ICON_RESOURCE_DIR: &str = "/me/r4ven/KorTerm/icons/scalable/actions";
#[cfg(test)]
const KORKIT_ICON_RESOURCE_DIR: &str = "/me/r4ven/KorKit/icons/scalable/actions";

const PICKER_STYLE: &str = r#"
.icon-tile {
    border: 1px solid transparent;
    border-radius: 8px;
}
.icon-tile:hover {
    background-color: alpha(@theme_fg_color, 0.08);
}
.icon-tile.selected {
    background-color: alpha(@accent_bg_color, 0.24);
    border-color: @accent_bg_color;
}
"#;

static CUSTOM_REGISTERED: OnceLock<()> = OnceLock::new();

type Chosen = Rc<RefCell<Option<Box<dyn FnOnce(Option<String>)>>>>;

fn register_custom_resources() {
    CUSTOM_REGISTERED.get_or_init(|| {
        let bytes = glib::Bytes::from_static(include_bytes!(
            "../resources/korterm-custom-icons.gresource"
        ));
        let resource =
            gio::Resource::from_data(&bytes).expect("failed to load KorTerm custom icon resources");
        gio::resources_register(&resource);
    });
}

/// Registers KorKit's Tabler icons, KorTerm's custom icons, role sizing CSS, and picker styles.
/// Call after GTK has a display.
pub fn init() {
    kor_ui::icons::init();
    register_custom_resources();
    let display = gdk::Display::default().expect("GTK has no default display");
    gtk4::IconTheme::for_display(&display).add_resource_path(CUSTOM_RESOURCE_PATH);
    let provider = gtk4::CssProvider::new();
    provider.load_from_data(PICKER_STYLE);
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

#[derive(Clone, Copy, Debug)]
pub enum Role {
    Compact,
    Toolbar,
    Action,
    Host,
    Picker,
}

impl Role {
    fn into_kor(self) -> kor_ui::icons::Role {
        match self {
            Self::Compact => kor_ui::icons::Role::Compact,
            Self::Toolbar => kor_ui::icons::Role::Toolbar,
            Self::Action => kor_ui::icons::Role::Action,
            Self::Host => kor_ui::icons::Role::Card,
            Self::Picker => kor_ui::icons::Role::Picker,
        }
    }

    #[cfg(test)]
    fn size(self) -> i32 {
        self.into_kor().size()
    }

    #[cfg(test)]
    fn class(self) -> &'static str {
        self.into_kor().class()
    }

    #[cfg(test)]
    fn scaled_size(self, percent: u32) -> i32 {
        self.into_kor().scaled_size(percent)
    }
}

pub fn apply_role(image: &gtk4::Image, role: Role) {
    kor_ui::icons::apply_role(image, role.into_kor());
}

pub fn role_image(icon: &str, role: Role) -> Option<gtk4::Image> {
    kor_ui::icons::role_image(icon, role.into_kor())
}

/// Creates an icon-only button with the same size as nested action images.
pub fn named_button(name: &str) -> gtk4::Button {
    named_role_button(name, Role::Toolbar)
}

pub fn named_role_button(name: &str, role: Role) -> gtk4::Button {
    let button = gtk4::Button::new();
    let image = named_image(name);
    apply_role(&image, role);
    button.set_child(Some(&image));
    button
}

/// Creates a recolorable image for a known Tabler identifier.
/// Legacy quick-command callers use 20/22; migrate those sizes to the shared roles
/// here so callers can remain unchanged. Other explicit sizes keep their meaning.
pub fn image(icon: &str, size: i32) -> Option<gtk4::Image> {
    let name = themed_name(icon)?;
    let image = gtk4::Image::from_icon_name(&name);
    match legacy_role(size) {
        Some(role) => apply_role(&image, role),
        None => image.set_pixel_size(size),
    }
    Some(image)
}

fn legacy_role(size: i32) -> Option<Role> {
    match size {
        20 => Some(Role::Toolbar),
        22 => Some(Role::Action),
        _ => None,
    }
}

fn item_name(item: &glib::Object) -> Option<String> {
    let item = item.downcast_ref::<gtk4::StringObject>()?;
    let value = item.string();
    Some(
        value
            .split_once('\t')
            .map_or(value.as_str(), |x| x.0)
            .to_string(),
    )
}

fn choose(window: &gtk4::Window, chosen: &Chosen, item: Option<glib::Object>) {
    let Some(item) = item else {
        return;
    };
    let Some(name) = item_name(&item) else {
        return;
    };
    let Some(callback) = chosen.borrow_mut().take() else {
        return;
    };
    // GTK ещё обрабатывает активацию плитки. Закрываем окно после выхода из обработчика.
    let window = window.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(window) = window.upgrade() {
            window.close();
        }
        callback((!name.is_empty()).then_some(name));
    });
}

/// Opens a searchable, virtualized picker. `None` from the callback clears the icon.
pub fn pick(
    parent: Option<&gtk4::Window>,
    current: Option<&str>,
    selected: impl FnOnce(Option<String>) + 'static,
) {
    let window = gtk4::Window::builder()
        .title(crate::i18n::text("Choose an icon", "Выбор значка"))
        .modal(true)
        .default_width(760)
        .default_height(560)
        .build();
    if let Some(parent) = parent {
        window.set_transient_for(Some(parent));
    }
    crate::modal::style_window(&window, true);
    crate::modal::install_escape(&window);

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    root.set_margin_top(12);
    root.set_margin_bottom(12);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let search = gtk4::SearchEntry::new();
    search.set_placeholder_text(Some(crate::i18n::text(
        "Search Tabler icons",
        "Поиск значков Tabler",
    )));
    root.append(&search);

    let source = gtk4::StringList::new(&[]);
    source.append(&format!(
        "\t{}",
        crate::i18n::text(
            "no icon none remove clear default",
            "без значка нет убрать очистить по умолчанию"
        )
    ));
    let unknown = current
        .filter(|icon| !contains(icon) && kor_ui::icons::preservable_unknown(icon))
        .map(str::to_string);
    if let Some(icon) = &unknown {
        source.append(&format!(
            "{icon}\t{}",
            crate::i18n::text("current unavailable icon", "текущий недоступный значок")
        ));
    }
    for (name, search_terms) in kor_ui::icons::catalog_entries() {
        source.append(&format!("{name}\t{search_terms}"));
    }

    let query = Rc::new(RefCell::new(Vec::<String>::new()));
    let filter = gtk4::CustomFilter::new({
        let query = Rc::clone(&query);
        move |object| {
            let Some(item) = object.downcast_ref::<gtk4::StringObject>() else {
                return false;
            };
            let value = item.string().to_ascii_lowercase();
            query.borrow().iter().all(|term| value.contains(term))
        }
    });
    let filtered = gtk4::FilterListModel::new(Some(source), Some(filter.clone()));
    let selection = gtk4::SingleSelection::new(Some(filtered.clone()));

    let factory = gtk4::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let tile = gtk4::Box::new(gtk4::Orientation::Vertical, 5);
        tile.add_css_class("icon-tile");
        let weak_tile = tile.downgrade();
        item.connect_selected_notify(move |item| {
            let Some(tile) = weak_tile.upgrade() else {
                return;
            };
            if item.is_selected() {
                tile.add_css_class("selected");
            } else {
                tile.remove_css_class("selected");
            }
        });
        tile.set_margin_top(8);
        tile.set_margin_bottom(8);
        tile.set_margin_start(8);
        tile.set_margin_end(8);
        let icon = gtk4::Image::new();
        apply_role(&icon, Role::Picker);
        let label = gtk4::Label::new(None);
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        label.set_max_width_chars(16);
        tile.append(&icon);
        tile.append(&label);
        item.set_child(Some(&tile));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let Some(value) = item.item().and_then(|x| item_name(&x)) else {
            return;
        };
        let Some(tile) = item.child().and_downcast::<gtk4::Box>() else {
            return;
        };
        if item.is_selected() {
            tile.add_css_class("selected");
        } else {
            tile.remove_css_class("selected");
        }
        let Some(icon) = tile.first_child().and_downcast::<gtk4::Image>() else {
            return;
        };
        let Some(label) = icon.next_sibling().and_downcast::<gtk4::Label>() else {
            return;
        };
        // GridView переиспользует плитки. Нативная подсказка не добавляет дочерний popover.
        if value.is_empty() {
            icon.set_icon_name(Some("korkit-tabler-circle-off-symbolic"));
            label.set_text(crate::i18n::text("No icon", "Без значка"));
            tile.set_tooltip_text(Some(crate::i18n::text(
                "Use no custom icon",
                "Не использовать пользовательский значок",
            )));
        } else if let Some(name) = themed_name(&value) {
            icon.set_icon_name(Some(&name));
            let title = value.replace('-', " ");
            label.set_text(&title);
            tile.set_tooltip_text(Some(&title));
        } else {
            icon.set_icon_name(Some("korkit-tabler-alert-triangle-symbolic"));
            let title = if crate::i18n::is_russian() {
                format!("{value} (недоступен)")
            } else {
                format!("{value} (unavailable)")
            };
            label.set_text(&title);
            tile.set_tooltip_text(Some(&if crate::i18n::is_russian() {
                format!("Сохранить идентификатор недоступного значка «{value}» или выбрать замену")
            } else {
                format!("Keep the unavailable icon identifier “{value}”, or choose a replacement")
            }));
        }
    });

    let grid = gtk4::GridView::new(Some(selection.clone()), Some(factory));
    grid.set_max_columns(8);
    grid.set_min_columns(3);
    grid.set_single_click_activate(false);
    let scroller = gtk4::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&grid)
        .build();
    root.append(&scroller);

    if let Some(position) = current.and_then(kor_ui::icons::catalog_position) {
        selection.set_selected((position + 1) as u32);
    } else if unknown.is_some() {
        selection.set_selected(1);
    } else {
        selection.set_selected(0);
    }

    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    actions.add_css_class("korterm-modal-actions");
    actions.set_halign(gtk4::Align::End);
    let cancel = gtk4::Button::with_label(crate::i18n::text("Cancel", "Отмена"));
    cancel.add_css_class("korterm-modal-cancel");
    let apply = gtk4::Button::with_label(crate::i18n::text("Select", "Выбрать"));
    apply.add_css_class("suggested-action");
    apply.set_sensitive(selection.selected_item().is_some());
    selection.connect_selected_notify({
        let apply = apply.clone();
        move |selection| apply.set_sensitive(selection.selected_item().is_some())
    });
    actions.append(&cancel);
    actions.append(&apply);
    root.append(&actions);
    window.set_child(Some(&crate::modal::wrap_body(&root)));

    let chosen: Chosen = Rc::new(RefCell::new(Some(Box::new(selected))));
    search.connect_search_changed({
        let query = Rc::clone(&query);
        let filter = filter.clone();
        move |search| {
            *query.borrow_mut() = search
                .text()
                .split_whitespace()
                .map(|word| word.to_ascii_lowercase())
                .collect();
            filter.changed(gtk4::FilterChange::Different);
        }
    });
    cancel.connect_clicked({
        let window = window.downgrade();
        move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        }
    });
    apply.connect_clicked({
        let window = window.downgrade();
        let chosen = Rc::clone(&chosen);
        let selection = selection.clone();
        move |_| {
            if let Some(window) = window.upgrade() {
                choose(&window, &chosen, selection.selected_item());
            }
        }
    });
    grid.connect_activate({
        let window = window.downgrade();
        let chosen = Rc::clone(&chosen);
        let filtered = filtered.clone();
        move |_, position| {
            if let Some(window) = window.upgrade() {
                choose(&window, &chosen, filtered.item(position));
            }
        }
    });
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_icon_picker_closes_after_grid_activation() {
        gtk4::init().expect("VM GTK display");
        init();
        let parent = gtk4::Window::new();
        parent.present();
        let result = Rc::new(RefCell::new(Vec::new()));
        let captured = result.clone();
        pick(Some(&parent), None, move |icon| {
            captured.borrow_mut().push(icon)
        });
        let window = gtk4::Window::list_toplevels()
            .into_iter()
            .find_map(|widget| {
                widget
                    .downcast::<gtk4::Window>()
                    .ok()
                    .filter(|w| w.transient_for().as_ref() == Some(&parent))
            })
            .unwrap();
        let shell = window.child().unwrap().downcast::<gtk4::Box>().unwrap();
        assert_eq!(shell.margin_top(), 0);
        assert_eq!(shell.margin_bottom(), 0);
        assert_eq!(shell.margin_start(), 0);
        assert_eq!(shell.margin_end(), 0);
        let root = shell
            .first_child()
            .unwrap()
            .downcast::<gtk4::Box>()
            .unwrap();
        let search = root
            .first_child()
            .unwrap()
            .downcast::<gtk4::SearchEntry>()
            .unwrap();
        let scroll = search
            .next_sibling()
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .unwrap();
        let grid = scroll
            .child()
            .unwrap()
            .downcast::<gtk4::GridView>()
            .unwrap();
        search.set_text("device desktop");
        search.emit_by_name::<()>("search-changed", &[]);
        let model = grid.model().unwrap();
        let position = (0..model.n_items())
            .find(|&at| {
                model.item(at).and_then(|item| item_name(&item)).as_deref()
                    == Some("device-desktop")
            })
            .unwrap();
        grid.emit_by_name::<()>("activate", &[&position]);
        grid.emit_by_name::<()>("activate", &[&position]);
        assert!(window.is_visible());
        assert!(result.borrow().is_empty());
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while result.borrow().is_empty() && std::time::Instant::now() < deadline {
            context.iteration(false);
        }
        assert!(!window.is_visible());
        assert_eq!(*result.borrow(), [Some("device-desktop".into())]);
        parent.close();
    }

    #[test]
    #[ignore = "requires a GTK display; run under xvfb-run"]
    fn action_images_and_button_children_use_shared_sizes() {
        gtk4::init().expect("GTK display");
        init();
        let theme = gtk4::IconTheme::for_display(&gdk::Display::default().unwrap());
        for icon in [
            "copy",
            "text-plus",
            "player-play",
            "player-stop",
            "plus",
            "alert-triangle",
            "device-desktop",
            "select-all",
            "history",
            "list",
            "user",
            "sparkles",
            "menu-2",
        ] {
            assert!(theme.has_icon(&format!(
                "{}{icon}{}",
                kor_ui::icons::ICON_PREFIX,
                kor_ui::icons::ICON_SUFFIX
            )));
        }
        let image = named_image("korkit-tabler-copy-symbolic");
        assert_eq!(image.pixel_size(), Role::Action.size());
        assert!(image.has_css_class(Role::Action.class()));
        let button = named_button("korkit-tabler-plus-symbolic");
        let child = button.child().unwrap().downcast::<gtk4::Image>().unwrap();
        assert_eq!(child.pixel_size(), Role::Toolbar.size());
        assert!(child.has_css_class(Role::Toolbar.class()));
        assert!(!child.has_css_class(Role::Action.class()));
        let menu = gtk4::MenuButton::new();
        menu.set_child(Some(&image));
        assert_eq!(menu.child().unwrap(), image);
        apply_role(&image, Role::Host);
        assert_eq!(image.pixel_size(), Role::Host.size());
        assert!(!image.has_css_class(Role::Action.class()));
    }

    #[test]
    fn roles_have_consistent_sizes_without_global_image_selectors() {
        assert_eq!(Role::Toolbar.size(), 22);
        assert_eq!(Role::Action.size(), 22);
        assert_eq!(Role::Host.size(), 28);
        assert_eq!(Role::Picker.size(), 30);
        assert_eq!(Role::Toolbar.scaled_size(75), 22);
        assert_eq!(Role::Action.scaled_size(110), 24);
        assert_eq!(Role::Host.scaled_size(200), 33);
        assert_eq!(Role::Picker.scaled_size(200), 36);
        assert_eq!(legacy_role(20).unwrap().size(), 22);
        assert_eq!(legacy_role(22).unwrap().size(), 22);
        assert!(legacy_role(18).is_none());
        for role in [Role::Toolbar, Role::Action, Role::Host, Role::Picker] {
            assert!(kor_ui::icons::ICON_ROLE_STYLE.contains(role.class()));
        }
        assert!(!kor_ui::icons::ICON_ROLE_STYLE.contains("button > image"));
        assert!(!kor_ui::icons::ICON_ROLE_STYLE.contains("@kor_"));
        assert!(!PICKER_STYLE.contains("button > image"));
        assert!(!PICKER_STYLE.contains("color: #eceff4"));
    }

    #[test]
    fn catalog_is_sorted_unique_and_has_expected_icons() {
        let names: Vec<&str> = kor_ui::icons::catalog_entries()
            .map(|(name, _)| name)
            .collect();
        assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
        for icon in ["database", "server", "terminal"] {
            assert!(contains(icon), "missing {icon}");
        }
    }

    #[test]
    fn new_session_symbolic_icon_is_embedded() {
        register_custom_resources();
        let path = format!("{CUSTOM_ICON_RESOURCE_DIR}/korterm-terminal-plus-symbolic.svg");
        assert!(gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE).is_ok());
    }

    #[test]
    fn application_ui_icons_and_gtk_control_aliases_are_embedded() {
        assert!(contains("alert-triangle"));
        for icon in [
            "alert-triangle",
            "arrow-down",
            "arrow-left",
            "arrow-right",
            "arrow-up",
            "browser-plus",
            "chevron-down",
            "chevron-left",
            "chevron-right",
            "chevron-up",
            "circle-off",
            "clear-all",
            "clipboard",
            "columns-2",
            "copy",
            "device-desktop",
            "dots-vertical",
            "edit",
            "eye",
            "file-text",
            "folder",
            "folder-open",
            "folder-plus",
            "folder-share",
            "icons",
            "info-circle",
            "key",
            "keyboard",
            "layout-rows",
            "list",
            "menu-2",
            "player-play",
            "player-record",
            "player-stop",
            "plus",
            "refresh",
            "search",
            "select-all",
            "server",
            "settings",
            "skull",
            "sparkles",
            "square-plus",
            "terminal-2",
            "text-plus",
            "trash",
            "user",
            "x",
        ] {
            assert!(contains(icon), "missing UI icon {icon}");
        }
        for alias in [
            "pan-down-symbolic",
            "pan-end-symbolic",
            "pan-end-symbolic-rtl",
            "pan-up-symbolic",
        ] {
            let path = format!("{KORKIT_ICON_RESOURCE_DIR}/{alias}.svg");
            assert!(
                gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE).is_ok(),
                "missing GTK control alias {alias}"
            );
        }
    }

    #[test]
    fn unsafe_or_unknown_identifiers_are_not_resource_names() {
        for icon in ["", "../server", "server/other", "not-a-tabler-icon"] {
            assert!(!contains(icon));
            assert!(themed_name(icon).is_none());
        }
        assert!(kor_ui::icons::preservable_unknown("future-server-2"));
        assert!(!kor_ui::icons::preservable_unknown("../server"));
        assert!(!kor_ui::icons::preservable_unknown("server\tother"));
    }

    #[test]
    fn every_catalog_entry_has_an_embedded_svg() {
        for (name, _) in kor_ui::icons::catalog_entries() {
            let path = format!(
                "{KORKIT_ICON_RESOURCE_DIR}/{}{name}{}.svg",
                kor_ui::icons::ICON_PREFIX,
                kor_ui::icons::ICON_SUFFIX
            );
            assert!(
                gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE).is_ok(),
                "missing resource for {name}"
            );
        }
        for path in [
            "/me/r4ven/KorKit/tabler/LICENSE",
            "/me/r4ven/KorKit/tabler/VERSION",
        ] {
            assert!(gio::resources_lookup_data(path, gio::ResourceLookupFlags::NONE).is_ok());
        }
    }
}
