//! StatusNotifierItem adapter backed by `kor_desktop::tray`.

use std::sync::mpsc::SyncSender;

use kor_desktop::tray::{
    TrayAction, TrayBadgeColor as KorBadge, TrayHandle, TrayIconAssets,
    TrayIconStyle as KorIconStyle, TrayMenuEntry,
};

use crate::i18n::text;
use crate::settings::{TrayBadgeColor, TrayIconStyle};

const COLOR_ICON_NAME: &str = "me.r4ven.KorTerm-tray";
const COLOR_SOURCES: &[(i32, &[u8])] = &[
    (16, include_bytes!("../../../data/icons/tray-16x16.png")),
    (22, include_bytes!("../../../data/icons/tray-22x22.png")),
    (24, include_bytes!("../../../data/icons/tray-24x24.png")),
    (32, include_bytes!("../../../data/icons/tray-32x32.png")),
    (48, include_bytes!("../../../data/icons/tray-48x48.png")),
    (64, include_bytes!("../../../data/icons/tray-64x64.png")),
];
const LIGHT_SVG: &[u8] = include_bytes!("../../../data/icons/tray-light.svg");
const DARK_SVG: &[u8] = include_bytes!("../../../data/icons/tray-dark.svg");

fn assets() -> TrayIconAssets {
    TrayIconAssets {
        color_icon_name: COLOR_ICON_NAME.into(),
        color_sources: COLOR_SOURCES,
        light_svg: Some(LIGHT_SVG),
        dark_svg: Some(DARK_SVG),
    }
}

fn menu_entries() -> Vec<TrayMenuEntry> {
    vec![
        TrayMenuEntry::Item {
            id: "show".into(),
            label: text("Show", "Показать").into(),
            icon_name: "window-new".into(),
        },
        TrayMenuEntry::Item {
            id: "hide".into(),
            label: text("Hide", "Скрыть").into(),
            icon_name: "window-minimize".into(),
        },
        TrayMenuEntry::Separator,
        TrayMenuEntry::Item {
            id: "preferences".into(),
            label: text("Preferences", "Настройки").into(),
            icon_name: "preferences-system".into(),
        },
        TrayMenuEntry::Item {
            id: "about".into(),
            label: text("About", "О программе").into(),
            icon_name: "help-about".into(),
        },
        TrayMenuEntry::Separator,
        TrayMenuEntry::Item {
            id: "quit".into(),
            label: text("Quit", "Выйти").into(),
            icon_name: "application-exit".into(),
        },
    ]
}

fn map_style(style: TrayIconStyle) -> KorIconStyle {
    match style {
        TrayIconStyle::Color => KorIconStyle::Color,
        TrayIconStyle::Light => KorIconStyle::Light,
        TrayIconStyle::Dark => KorIconStyle::Dark,
    }
}

fn map_badge(badge: TrayBadgeColor) -> KorBadge {
    badge.rgb().map_or(KorBadge::None, KorBadge::Custom)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Toggle,
    Show,
    Hide,
    Preferences,
    About,
    Quit,
}

impl Command {
    pub(crate) fn from_action(action: TrayAction) -> Option<Self> {
        match action {
            TrayAction::Activate => Some(Self::Toggle),
            TrayAction::Menu(id) => match id.as_str() {
                "show" => Some(Self::Show),
                "hide" => Some(Self::Hide),
                "preferences" => Some(Self::Preferences),
                "about" => Some(Self::About),
                "quit" => Some(Self::Quit),
                _ => None,
            },
        }
    }
}

/// Main-thread owner of the optional tray runtime.
pub(crate) struct Manager {
    handle: TrayHandle,
}

fn format_tray_id(app_id: &str) -> String {
    app_id
        .strip_prefix(&format!("{}.", crate::APP_ID))
        .filter(|suffix| !suffix.is_empty())
        .map_or_else(
            || "korterm".to_string(),
            |suffix| format!("korterm-{suffix}"),
        )
}

fn format_tray_title(profile_name: &str) -> String {
    if profile_name.is_empty() {
        "KorTerm".to_string()
    } else {
        format!("KorTerm — {profile_name}")
    }
}

impl Manager {
    pub(crate) fn new(actions: SyncSender<TrayAction>, app_id: &str, profile_name: &str) -> Self {
        Self {
            handle: TrayHandle::new(
                format_tray_id(app_id),
                format_tray_title(profile_name),
                assets(),
                menu_entries(),
                actions,
            ),
        }
    }

    pub(crate) fn set_profile_name(&self, profile_name: &str) {
        self.handle.set_tooltip(format_tray_title(profile_name));
    }

    pub(crate) fn configure(
        &self,
        enabled: bool,
        style: TrayIconStyle,
        badge: TrayBadgeColor,
    ) -> Result<(), String> {
        self.handle
            .configure(enabled, map_style(style), map_badge(badge))
    }

    pub(crate) fn available(&self) -> bool {
        self.handle.available()
    }

    pub(crate) fn stop(&self) {
        self.handle.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kor_desktop::tray::{paint_badge, png_icon_at_size, render_pixmaps, TrayIcon};

    #[test]
    fn badges_preserve_size_and_change_only_the_bottom_right() {
        let tray_assets = assets();
        for style in [
            TrayIconStyle::Color,
            TrayIconStyle::Light,
            TrayIconStyle::Dark,
        ] {
            let icons = render_pixmaps(
                &tray_assets,
                map_style(style),
                map_badge(TrayBadgeColor::Blue),
            )
            .unwrap();
            assert_eq!(icons.len(), 6);
            for icon in icons {
                assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
                assert!(icon.data.as_chunks::<4>().0.contains(&[255, 136, 192, 208]));
            }
        }
        let mut icon = TrayIcon {
            width: 16,
            height: 16,
            data: vec![0; 16 * 16 * 4],
        };
        paint_badge(&mut icon, [136, 192, 208]);
        assert!(icon.data[..8 * 16 * 4].iter().all(|byte| *byte == 0));
        assert!(render_pixmaps(
            &tray_assets,
            map_style(TrayIconStyle::Color),
            map_badge(TrayBadgeColor::None),
        )
        .unwrap()
        .is_empty());
    }

    #[test]
    fn monochrome_icons_are_argb_sized_and_complete() {
        let tray_assets = assets();
        for style in [TrayIconStyle::Light, TrayIconStyle::Dark] {
            let icons = render_pixmaps(&tray_assets, map_style(style), KorBadge::None)
                .expect("monochrome icons");
            assert_eq!(icons.len(), 6);
            for icon in icons {
                assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
            }
        }
        assert!(render_pixmaps(
            &tray_assets,
            map_style(TrayIconStyle::Color),
            KorBadge::None
        )
        .unwrap()
        .is_empty());
    }

    #[test]
    fn color_tray_pngs_decode_directly_via_gdk_texture() {
        for (size, bytes) in COLOR_SOURCES {
            let icon = png_icon_at_size(bytes, *size)
                .expect("PNG decode should succeed")
                .expect("bundled tray PNG must match its target size");
            assert_eq!((icon.width, icon.height), (*size, *size));
            assert_eq!(icon.data.len(), (*size * *size * 4) as usize);
            assert!(png_icon_at_size(bytes, 0).is_err());
        }
    }

    #[test]
    fn id_title_and_action_mapping_preserve_contract() {
        assert_eq!(format_tray_id(crate::APP_ID), "korterm");
        assert_eq!(
            format_tray_id(&format!("{}.work", crate::APP_ID)),
            "korterm-work"
        );
        assert_eq!(format_tray_title(""), "KorTerm");
        assert_eq!(format_tray_title("Work"), "KorTerm — Work");

        assert_eq!(
            Command::from_action(TrayAction::Activate),
            Some(Command::Toggle)
        );
        assert_eq!(
            Command::from_action(TrayAction::Menu("show".into())),
            Some(Command::Show)
        );
        assert_eq!(
            Command::from_action(TrayAction::Menu("hide".into())),
            Some(Command::Hide)
        );
        assert_eq!(
            Command::from_action(TrayAction::Menu("preferences".into())),
            Some(Command::Preferences)
        );
        assert_eq!(
            Command::from_action(TrayAction::Menu("about".into())),
            Some(Command::About)
        );
        assert_eq!(
            Command::from_action(TrayAction::Menu("quit".into())),
            Some(Command::Quit)
        );
        assert_eq!(
            Command::from_action(TrayAction::Menu("unknown".into())),
            None
        );
        assert_eq!(
            map_badge(TrayBadgeColor::Orange),
            KorBadge::Custom([208, 135, 112])
        );
        assert_eq!(
            map_badge(TrayBadgeColor::Blue),
            KorBadge::Custom([136, 192, 208])
        );
    }
}
