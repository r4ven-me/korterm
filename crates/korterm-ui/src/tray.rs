//! StatusNotifierItem integration. The tray thread communicates with GTK only through a bounded
//! command queue; GTK objects always remain on the main thread.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;

use crate::i18n::text;

const ICON_NAME: &str = "me.r4ven.KorTerm-tray";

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
        ICON_NAME.into()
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
    online: Arc<AtomicBool>,
}

impl Runtime {
    fn start(
        id: String,
        commands: SyncSender<Command>,
        online: Arc<AtomicBool>,
        title: Arc<Mutex<String>>,
    ) -> Result<Self, ksni::Error> {
        let offline_at_spawn = Arc::new(AtomicBool::new(false));
        // Without this, a watcher that is not yet on the bus (korterm can autostart before the
        // desktop's own tray service does) fails the whole spawn outright, leaving no tray and no
        // retry. With it, that case is a soft failure routed to `watcher_offline` below instead,
        // and the watcher is picked up later if and when it appears.
        let handle = TrayItem {
            id,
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
        Ok(Self { handle, online })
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

    pub(crate) fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        if enabled {
            if self.runtime.borrow().is_some() {
                return Ok(());
            }
            let runtime = Runtime::start(
                self.id.clone(),
                self.commands.clone(),
                Arc::clone(&self.online),
                Arc::clone(&self.title),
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
