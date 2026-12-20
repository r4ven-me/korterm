//! StatusNotifierItem integration. The tray thread communicates with GTK only through a bounded
//! command queue; GTK objects always remain on the main thread.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use gtk4::{gdk_pixbuf, gio, glib};
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;

use crate::i18n::text;
use crate::settings::TrayIconStyle;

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

fn icon_at_size(svg: &'static [u8], size: i32) -> Result<ksni::Icon, String> {
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(svg));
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
    let pixels = pixbuf.read_pixel_bytes();
    let width = pixbuf.width() as usize;
    let height = pixbuf.height() as usize;
    let rowstride = pixbuf.rowstride() as usize;
    let row_bytes = width * channels;
    if rowstride < row_bytes || pixels.len() < rowstride * height.saturating_sub(1) + row_bytes {
        return Err("pixbuf rows are shorter than their pixels".into());
    }
    let mut data = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let start = y * rowstride;
        for pixel in pixels[start..start + row_bytes].chunks_exact(channels) {
            // StatusNotifierItem expects alpha first (network-order ARGB), not Pixbuf's RGBA.
            data.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
        }
    }
    Ok(ksni::Icon {
        width: width as i32,
        height: height as i32,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pixmaps.clone()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Command::Toggle);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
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
    if profile_name.is_empty() || profile_name == crate::profiles::DEFAULT_PROFILE {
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

    pub(crate) fn configure(&self, enabled: bool, style: TrayIconStyle) -> Result<(), String> {
        if enabled {
            if let Some(runtime) = self.runtime.borrow_mut().as_mut() {
                if runtime.style != style {
                    let pixmaps = monochrome_pixmaps(style)?;
                    runtime
                        .handle
                        .update(|item| item.pixmaps = pixmaps)
                        .ok_or_else(|| "system tray service stopped".to_string())?;
                    runtime.style = style;
                }
                return Ok(());
            }
            let pixmaps = monochrome_pixmaps(style)?;
            let runtime = Runtime::start(
                self.id.clone(),
                self.commands.clone(),
                Arc::clone(&self.online),
                Arc::clone(&self.title),
                style,
                pixmaps,
            )
            .map_err(|err| err.to_string())?;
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
