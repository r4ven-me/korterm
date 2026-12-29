//! StatusNotifierItem integration. The tray thread communicates with GTK only through a bounded
//! command queue; GTK objects always remain on the main thread.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use gtk4::prelude::TextureExt;
use gtk4::{gdk, gdk_pixbuf, gio, glib};
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;

use crate::i18n::text;
use crate::settings::{TrayBadgeColor, TrayIconStyle};

const COLOR_ICON_NAME: &str = "me.r4ven.KorTerm-tray";

// Decode on the main thread. The tray service only receives owned ARGB bytes, so it does not
// need to find an SVG in the panel's icon theme or use its cache.
fn monochrome_pixmaps(style: TrayIconStyle) -> Result<Vec<ksni::Icon>, String> {
    let svg: &[u8] = match style {
        TrayIconStyle::Color => return Ok(Vec::new()),
        TrayIconStyle::Light => include_bytes!("../../../data/icons/tray-light.svg"),
        TrayIconStyle::Dark => include_bytes!("../../../data/icons/tray-dark.svg"),
    };
    let icons = [16, 22, 24, 32, 48, 64]
        .into_iter()
        .map(|size| {
            icon_at_size(svg, size)
                .map_err(|err| format!("cannot render {size}px monochrome tray icon: {err}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(icons)
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

fn png_icon_at_size(png: &'static [u8], size: i32) -> Result<Option<ksni::Icon>, String> {
    if size <= 0 {
        return Err("tray icon size must be positive".into());
    }
    let texture =
        gdk::Texture::from_bytes(&glib::Bytes::from_static(png)).map_err(|err| err.to_string())?;
    let width = texture.width();
    let height = texture.height();
    if width <= 0 || height <= 0 {
        return Err("tray icon has non-positive dimensions".into());
    }
    if width != size || height != size {
        return Ok(None);
    }
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::A8r8g8b8);
    let (pixels, rowstride) = downloader.download_bytes();
    let width_usize = width as usize;
    let height_usize = height as usize;
    let row_bytes = width_usize
        .checked_mul(4)
        .ok_or_else(|| "tray icon dimensions overflow".to_string())?;
    let min_len = rowstride
        .checked_mul(height_usize - 1)
        .and_then(|n| n.checked_add(row_bytes))
        .ok_or_else(|| "tray icon stride overflows".to_string())?;
    let total_bytes = row_bytes
        .checked_mul(height_usize)
        .ok_or_else(|| "tray icon buffer size overflows".to_string())?;
    if rowstride < row_bytes || pixels.len() < min_len {
        return Err("texture rows are shorter than their pixels".into());
    }
    let mut data = Vec::with_capacity(total_bytes);
    for y in 0..height_usize {
        let start = y * rowstride;
        data.extend_from_slice(&pixels[start..start + row_bytes]);
    }
    Ok(Some(ksni::Icon {
        width,
        height,
        data,
    }))
}

fn icon_at_size(bytes: &'static [u8], size: i32) -> Result<ksni::Icon, String> {
    if size <= 0 {
        return Err("tray icon size must be positive".into());
    }
    if bytes.starts_with(PNG_MAGIC) {
        if let Some(icon) = png_icon_at_size(bytes, size)? {
            return Ok(icon);
        }
    }
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(bytes));
    let pixbuf =
        gdk_pixbuf::Pixbuf::from_stream_at_scale(&stream, size, size, true, gio::Cancellable::NONE)
            .map_err(|err| err.to_string())?;
    let channels = pixbuf.n_channels() as usize;
    if channels != 4 || pixbuf.bits_per_sample() != 8 {
        return Err(format!(
            "unexpected pixbuf layout: {channels} channels, {} bits",
            pixbuf.bits_per_sample()
        ));
    }
    let raw_w = pixbuf.width();
    let raw_h = pixbuf.height();
    let raw_stride = pixbuf.rowstride();
    if raw_w <= 0 || raw_h <= 0 || raw_stride < 0 {
        return Err("pixbuf has invalid dimensions".into());
    }
    let pixels = pixbuf.read_pixel_bytes();
    let width = raw_w as usize;
    let height = raw_h as usize;
    let rowstride = raw_stride as usize;
    let row_bytes = width
        .checked_mul(channels)
        .ok_or_else(|| "pixbuf dimensions overflow".to_string())?;
    let min_len = rowstride
        .checked_mul(height - 1)
        .and_then(|n| n.checked_add(row_bytes))
        .ok_or_else(|| "pixbuf stride overflows".to_string())?;
    let total_bytes = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "pixbuf buffer size overflows".to_string())?;
    if rowstride < row_bytes || pixels.len() < min_len {
        return Err("pixbuf rows are shorter than their pixels".into());
    }
    let mut data = Vec::with_capacity(total_bytes);
    for y in 0..height {
        let start = y * rowstride;
        for pixel in pixels[start..start + row_bytes].chunks_exact(channels) {
            // StatusNotifierItem expects alpha first (network-order ARGB), not Pixbuf's RGBA.
            data.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
        }
    }
    Ok(ksni::Icon {
        width: raw_w,
        height: raw_h,
        data,
    })
}

fn tray_pixmaps(style: TrayIconStyle, badge: TrayBadgeColor) -> Result<Vec<ksni::Icon>, String> {
    let mut icons = if style == TrayIconStyle::Color && badge != TrayBadgeColor::None {
        let sources: [(i32, &'static [u8]); 6] = [
            (16, include_bytes!("../../../data/icons/tray-16x16.png")),
            (22, include_bytes!("../../../data/icons/tray-22x22.png")),
            (24, include_bytes!("../../../data/icons/tray-24x24.png")),
            (32, include_bytes!("../../../data/icons/tray-32x32.png")),
            (48, include_bytes!("../../../data/icons/tray-48x48.png")),
            (64, include_bytes!("../../../data/icons/tray-64x64.png")),
        ];
        sources
            .into_iter()
            .map(|(size, bytes)| icon_at_size(bytes, size))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        monochrome_pixmaps(style)?
    };
    if let Some(rgb) = badge.rgb() {
        for icon in &mut icons {
            paint_badge(icon, rgb);
        }
    }
    Ok(icons)
}

fn paint_badge(icon: &mut ksni::Icon, rgb: [u8; 3]) {
    if icon.width <= 0 || icon.height <= 0 {
        return;
    }
    let Some(expected) = (icon.width as usize)
        .checked_mul(icon.height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return;
    };
    if icon.data.len() < expected {
        return;
    }
    let size = icon.width.min(icon.height) as f64;
    let radius = size * 0.22;
    let center_x = icon.width as f64 - radius - size * 0.025;
    let center_y = icon.height as f64 - radius - size * 0.025;
    let border = (size * 0.055).max(1.0);
    for y in 0..icon.height {
        for x in 0..icon.width {
            let distance =
                ((x as f64 + 0.5 - center_x).powi(2) + (y as f64 + 0.5 - center_y).powi(2)).sqrt();
            let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if coverage == 0.0 {
                continue;
            }
            // A dark outline separates the badge from both the icon and a light panel.
            let fill = (radius - border + 0.5 - distance).clamp(0.0, 1.0);
            let offset = ((y * icon.width + x) * 4) as usize;
            let pixel = &mut icon.data[offset..offset + 4];
            let old_alpha = pixel[0] as f64 / 255.0;
            let alpha = coverage + old_alpha * (1.0 - coverage);
            for channel in 0..3 {
                let color = 32.0 * (1.0 - fill) + rgb[channel] as f64 * fill;
                pixel[channel + 1] = ((color * coverage
                    + pixel[channel + 1] as f64 * old_alpha * (1.0 - coverage))
                    / alpha)
                    .round() as u8;
            }
            pixel[0] = (alpha * 255.0).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_preserve_size_and_change_only_the_bottom_right() {
        for style in [
            TrayIconStyle::Color,
            TrayIconStyle::Light,
            TrayIconStyle::Dark,
        ] {
            let icons = tray_pixmaps(style, TrayBadgeColor::Blue).unwrap();
            assert_eq!(icons.len(), 6);
            for icon in icons {
                assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
                assert!(icon.data.as_chunks::<4>().0.contains(&[255, 136, 192, 208]));
            }
        }
        let mut icon = ksni::Icon {
            width: 16,
            height: 16,
            data: vec![0; 16 * 16 * 4],
        };
        paint_badge(&mut icon, [136, 192, 208]);
        assert!(icon.data[..8 * 16 * 4].iter().all(|byte| *byte == 0));
        assert!(tray_pixmaps(TrayIconStyle::Color, TrayBadgeColor::None)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn profile_name_is_present_in_menu_and_tooltip() {
        use ksni::Tray;
        let (commands, _) = std::sync::mpsc::sync_channel(1);
        let mut tray = TrayItem {
            id: "test".into(),
            pixmaps: vec![],
            commands,
            online: Arc::new(AtomicBool::new(false)),
            title: Arc::new(Mutex::new(format_tray_title("Work"))),
            offline_at_spawn: Arc::new(AtomicBool::new(false)),
        };
        assert_eq!(tray.tool_tip().title, "KorTerm — Work");
        let ksni::MenuItem::Standard(header) = tray.menu().remove(0) else {
            panic!("missing profile header")
        };
        assert_eq!(header.label, "KorTerm — Work");
        assert!(!header.enabled);
        tray.title = Arc::new(Mutex::new(format_tray_title("Default")));
        assert_eq!(tray.tool_tip().title, "KorTerm — Default");
    }

    #[test]
    fn color_tray_pngs_decode_directly_via_gdk_texture() {
        let sources: [(i32, &'static [u8]); 6] = [
            (16, include_bytes!("../../../data/icons/tray-16x16.png")),
            (22, include_bytes!("../../../data/icons/tray-22x22.png")),
            (24, include_bytes!("../../../data/icons/tray-24x24.png")),
            (32, include_bytes!("../../../data/icons/tray-32x32.png")),
            (48, include_bytes!("../../../data/icons/tray-48x48.png")),
            (64, include_bytes!("../../../data/icons/tray-64x64.png")),
        ];
        for (size, bytes) in sources {
            let icon = png_icon_at_size(bytes, size)
                .expect("PNG decode should succeed")
                .expect("bundled tray PNG must match its target size");
            assert_eq!((icon.width, icon.height), (size, size));
            assert_eq!(icon.data.len(), (size * size * 4) as usize);
            assert!(png_icon_at_size(bytes, 0).is_err());
        }
        for (width, height, len) in [(0, 16, 0), (-4, 4, 64), (4, -4, 64), (4, 4, 10)] {
            let mut icon = ksni::Icon {
                width,
                height,
                data: vec![0; len],
            };
            paint_badge(&mut icon, [136, 192, 208]);
            assert!(icon.data.iter().all(|byte| *byte == 0));
        }
    }

    #[test]
    fn monochrome_icons_are_argb_sized_and_complete() {
        for style in [TrayIconStyle::Light, TrayIconStyle::Dark] {
            let icons = monochrome_pixmaps(style).expect("monochrome icons");
            assert_eq!(icons.len(), 6);
            for icon in icons {
                assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
            }
        }
        assert!(monochrome_pixmaps(TrayIconStyle::Color).unwrap().is_empty());
    }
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

struct TrayItem {
    id: String,
    pixmaps: Vec<ksni::Icon>,
    commands: SyncSender<Command>,
    online: Arc<AtomicBool>,
    title: Arc<Mutex<String>>,
    /// Set by `watcher_offline` when it runs during this spawn: the watcher was briefly absent
    /// (often a race with the desktop's own startup), so `Runtime::start` must not then mark the
    /// tray online itself. ksni only calls `watcher_online` on a later recovery, never for a
    /// first registration that succeeds outright, which `Runtime::start` accounts for instead.
    offline_at_spawn: Arc<AtomicBool>,
}

impl TrayItem {
    fn send(&self, command: Command) {
        // User actions are low-volume. A bounded queue prevents an unresponsive GTK main loop
        // from turning repeated tray clicks into unbounded memory growth.
        let _ = self.commands.try_send(command);
    }
}

impl ksni::Tray for TrayItem {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn title(&self) -> String {
        self.title
            .lock()
            .map(|title| title.clone())
            .unwrap_or_else(|_| "KorTerm".into())
    }

    fn icon_name(&self) -> String {
        if self.pixmaps.is_empty() {
            COLOR_ICON_NAME.into()
        } else {
            String::new()
        }
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.title(),
            icon_name: self.icon_name(),
            icon_pixmap: self.icon_pixmap(),
            ..Default::default()
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pixmaps.clone()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Command::Toggle);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
            StandardItem {
                label: self.title().replace('_', "__"),
                enabled: false,
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
            item(text("Show", "Показать"), "window-new", Command::Show).into(),
            item(text("Hide", "Скрыть"), "window-minimize", Command::Hide).into(),
            ksni::MenuItem::Separator,
            item(
                text("Preferences", "Настройки"),
                "preferences-system",
                Command::Preferences,
            )
            .into(),
            item(text("About", "О программе"), "help-about", Command::About).into(),
            ksni::MenuItem::Separator,
            item(text("Quit", "Выйти"), "application-exit", Command::Quit).into(),
        ]
    }

    fn watcher_online(&self) {
        self.online.store(true, Ordering::Release);
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        self.online.store(false, Ordering::Release);
        self.offline_at_spawn.store(true, Ordering::Release);
        eprintln!("korterm: system tray became unavailable: {reason:?}");
        true
    }
}

fn item(label: &str, icon_name: &str, command: Command) -> StandardItem<TrayItem> {
    StandardItem {
        label: label.into(),
        icon_name: icon_name.into(),
        activate: Box::new(move |tray| tray.send(command)),
        ..Default::default()
    }
}

/// A registered tray item. Dropping it unregisters the item.
struct Runtime {
    handle: Handle<TrayItem>,
    style: TrayIconStyle,
    badge: TrayBadgeColor,
    online: Arc<AtomicBool>,
}

impl Runtime {
    fn start(
        id: String,
        commands: SyncSender<Command>,
        online: Arc<AtomicBool>,
        title: Arc<Mutex<String>>,
        style: TrayIconStyle,
        pixmaps: Vec<ksni::Icon>,
    ) -> Result<Self, ksni::Error> {
        let offline_at_spawn = Arc::new(AtomicBool::new(false));
        // Without this, a watcher that is not yet on the bus (korterm can autostart before the
        // desktop's own tray service does) fails the whole spawn outright, leaving no tray and no
        // retry. With it, that case is a soft failure routed to `watcher_offline` below instead,
        // and the watcher is picked up later if and when it appears.
        let handle = TrayItem {
            id,
            pixmaps,
            commands,
            online: Arc::clone(&online),
            title,
            offline_at_spawn: Arc::clone(&offline_at_spawn),
        }
        .assume_sni_available(true)
        .spawn()?;
        if !offline_at_spawn.load(Ordering::Acquire) {
            online.store(true, Ordering::Release);
        }
        Ok(Self {
            handle,
            style,
            badge: TrayBadgeColor::None,
            online,
        })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.online.store(false, Ordering::Release);
        // Sending shutdown is nonblocking; do not wait on D-Bus during application teardown.
        let _ = self.handle.shutdown();
    }
}

/// Main-thread owner of the optional tray runtime.
pub(crate) struct Manager {
    id: String,
    runtime: RefCell<Option<Runtime>>,
    commands: SyncSender<Command>,
    online: Arc<AtomicBool>,
    title: Arc<Mutex<String>>,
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
    pub(crate) fn new(commands: SyncSender<Command>, app_id: &str, profile_name: &str) -> Self {
        Self {
            id: format_tray_id(app_id),
            runtime: RefCell::new(None),
            commands,
            online: Arc::new(AtomicBool::new(false)),
            title: Arc::new(Mutex::new(format_tray_title(profile_name))),
        }
    }

    pub(crate) fn set_profile_name(&self, profile_name: &str) {
        let next = format_tray_title(profile_name);
        if let Ok(mut guard) = self.title.lock() {
            *guard = next;
        }
        if let Some(runtime) = self.runtime.borrow().as_ref() {
            let _ = runtime.handle.update(|_| {});
        }
    }

    pub(crate) fn configure(
        &self,
        enabled: bool,
        style: TrayIconStyle,
        badge: TrayBadgeColor,
    ) -> Result<(), String> {
        if enabled {
            if let Some(runtime) = self.runtime.borrow_mut().as_mut() {
                if runtime.style != style || runtime.badge != badge {
                    let pixmaps = tray_pixmaps(style, badge)?;
                    runtime
                        .handle
                        .update(|item| item.pixmaps = pixmaps)
                        .ok_or_else(|| "system tray service stopped".to_string())?;
                    runtime.style = style;
                    runtime.badge = badge;
                }
                return Ok(());
            }
            let pixmaps = tray_pixmaps(style, badge)?;
            let mut runtime = Runtime::start(
                self.id.clone(),
                self.commands.clone(),
                Arc::clone(&self.online),
                Arc::clone(&self.title),
                style,
                pixmaps,
            )
            .map_err(|err| err.to_string())?;
            runtime.badge = badge;
            self.runtime.replace(Some(runtime));
        } else {
            self.runtime.borrow_mut().take();
            self.online.store(false, Ordering::Release);
        }
        Ok(())
    }

    pub(crate) fn available(&self) -> bool {
        self.runtime.borrow().is_some() && self.online.load(Ordering::Acquire)
    }

    pub(crate) fn stop(&self) {
        self.runtime.borrow_mut().take();
        self.online.store(false, Ordering::Release);
    }
}
