//! The session recording plugin: which panes are recorded, and starting and stopping their
//! recorders (`korterm_record`) to match.
//!
//! What is recorded is kept where it belongs: a tab's own switch on the tab, so it moves with
//! the tab between groups, sessions and windows; a session's in its window's `Terminal`; the
//! switch for everything here, shared by every window. Each pane covered by one of them has its
//! own recorder, and so its own recording, in korecord's own format. A pane opened inside a
//! recorded tab or session is recorded from its start.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;

use gtk4::glib;
use korterm_record::{label_for, next_tty_name, Recorder, RecordingConfigError};
use zeroize::Zeroizing;

use crate::{Pane, Tab, Terminal};

#[derive(Clone, Default)]
enum KeyringPasswordState {
    #[default]
    Unchecked,
    Loading,
    Loaded(Option<Zeroizing<String>>),
    Failed(String),
}

thread_local! {
    /// Whether "Record everything" is on. Every window is on the GTK thread and shares it.
    static RECORD_ALL: Cell<bool> = const { Cell::new(false) };
    static KEYRING_PASSWORD: RefCell<KeyringPasswordState> =
        const { RefCell::new(KeyringPasswordState::Unchecked) };
    static KEYRING_GENERATION: Cell<u64> = const { Cell::new(0) };
    static REPAIR_PLAIN: Cell<bool> = const { Cell::new(false) };
    static REPAIR_WITH_PASSWORD: Cell<bool> = const { Cell::new(false) };
}

fn bump_keyring_generation() -> u64 {
    KEYRING_GENERATION.with(|gen| {
        let next = gen.get().wrapping_add(1);
        gen.set(next);
        next
    })
}

fn finish_keyring_lookup(gen: u64, result: Result<Option<Zeroizing<String>>, String>) -> bool {
    KEYRING_GENERATION.with(|current| {
        if current.get() != gen {
            return false;
        }
        KEYRING_PASSWORD.with(|state| {
            *state.borrow_mut() = match result {
                Ok(password) => KeyringPasswordState::Loaded(password.filter(|p| !p.is_empty())),
                Err(err) => KeyringPasswordState::Failed(err),
            };
        });
        true
    })
}

/// Stores the latest known recording password from Secret Service in the GTK-thread cache,
/// superseding any in-flight lookup.
pub fn set_cached_keyring_password(password: Option<Zeroizing<String>>) {
    bump_keyring_generation();
    let password = password.filter(|p| !p.is_empty());
    if password.is_some() {
        REPAIR_WITH_PASSWORD.with(|done| done.set(false));
    }
    KEYRING_PASSWORD.with(|state| {
        *state.borrow_mut() = KeyringPasswordState::Loaded(password);
    });
}

/// Returns whether Secret Service has a saved recording password according to the local
/// GTK-thread cache, or `None` if the cache is currently unchecked/loading/unavailable.
pub fn cached_keyring_has_password() -> Option<bool> {
    KEYRING_PASSWORD.with(|state| match &*state.borrow() {
        KeyringPasswordState::Loaded(pw) => Some(pw.is_some()),
        KeyringPasswordState::Unchecked
        | KeyringPasswordState::Loading
        | KeyringPasswordState::Failed(_) => None,
    })
}

/// Drops any cached recording password from memory and cancels in-flight lookup results.
pub fn clear_keyring_password() {
    bump_keyring_generation();
    KEYRING_PASSWORD.with(|state| {
        *state.borrow_mut() = KeyringPasswordState::Unchecked;
    });
}

/// Allows retrying Secret Service lookup when a previous attempt failed or returned no secret.
pub fn retry_keyring_if_missing() {
    KEYRING_PASSWORD.with(|state| {
        let reset = matches!(
            &*state.borrow(),
            KeyringPasswordState::Failed(_) | KeyringPasswordState::Loaded(None)
        );
        if reset {
            bump_keyring_generation();
            *state.borrow_mut() = KeyringPasswordState::Unchecked;
        }
    });
}

/// Starts an asynchronous Secret Service lookup if the password cache is `Unchecked`.
pub fn load_keyring_password(on_ready: impl FnOnce() + 'static) {
    let should_start =
        KEYRING_PASSWORD.with(|state| matches!(&*state.borrow(), KeyringPasswordState::Unchecked));
    if !should_start {
        return;
    }
    let gen = bump_keyring_generation();
    KEYRING_PASSWORD.with(|state| {
        *state.borrow_mut() = KeyringPasswordState::Loading;
    });
    glib::spawn_future_local(async move {
        let result = crate::keyring::lookup_recording_password()
            .await
            .map_err(|err| err.to_string());
        if finish_keyring_lookup(gen, result) {
            on_ready();
        }
    });
}

/// Finishes off sessions a past crash (of KorTerm or of `korec`) left pending — see
/// `korterm_record::repair_orphaned_sessions_with_password`. Runs off the GTK thread.
fn repair_once(password: Option<Zeroizing<String>>) {
    let password = password.filter(|p| !p.is_empty());
    let should_run = if password.is_some() {
        REPAIR_WITH_PASSWORD.with(|done| !done.replace(true))
    } else {
        REPAIR_PLAIN.with(|done| !done.replace(true))
    };
    if !should_run {
        return;
    }
    if password.is_some() {
        REPAIR_PLAIN.with(|done| done.set(true));
    }
    std::thread::spawn(move || {
        for line in korterm_record::repair_orphaned_sessions_with_password(password) {
            eprintln!("korterm: {line}");
        }
    });
}

pub fn record_all() -> bool {
    RECORD_ALL.with(Cell::get)
}

pub fn set_record_all(on: bool) {
    RECORD_ALL.with(|all| all.set(on));
}

/// Calls `f` with every tab of every session of `t`, and the id of the session it is in.
fn for_each_tab(t: &mut Terminal, mut f: impl FnMut(usize, &mut Tab)) {
    let current = t.current_id();
    let current_pos = t.current;
    let focus = t.focus;
    for tab in &mut t.tabs {
        f(current, tab);
    }
    for group in t.groups.iter_mut().filter(|group| group.id != focus) {
        for tab in &mut group.tabs {
            f(current, tab);
        }
    }
    for (pos, ws) in t.workspaces.iter_mut().enumerate() {
        if pos == current_pos {
            continue;
        }
        let ws_focus = ws.focus;
        let id = ws.id;
        for tab in &mut ws.tabs {
            f(id, tab);
        }
        for group in ws.groups.iter_mut().filter(|group| group.id != ws_focus) {
            for tab in &mut group.tabs {
                f(id, tab);
            }
        }
    }
}

/// Result of reconciling pane recorders for one terminal window.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncOutcome {
    pub errors: Vec<String>,
    pub needs_keyring_lookup: bool,
}

/// Formats a recording configuration error for display in alerts and Preferences, always naming
/// the file path and never exposing secret values.
pub fn format_config_error(err: &RecordingConfigError) -> String {
    let ru = crate::i18n::is_russian();
    match err {
        RecordingConfigError::ReadFailed { path, reason } => {
            if ru {
                format!(
                    "не удалось прочитать файл конфигурации {}: {reason}",
                    path.display()
                )
            } else {
                format!(
                    "could not read configuration file {}: {reason}",
                    path.display()
                )
            }
        }
        RecordingConfigError::Symlink { path } => {
            if ru {
                format!(
                    "символическая ссылка в пути конфигурации {} запрещена",
                    path.display()
                )
            } else {
                format!(
                    "symlink in configuration path {} is not allowed",
                    path.display()
                )
            }
        }
        RecordingConfigError::InvalidJson { path, reason } => {
            if ru {
                format!(
                    "некорректный JSON в файле конфигурации {}: {reason}",
                    path.display()
                )
            } else {
                format!(
                    "invalid JSON in configuration file {}: {reason}",
                    path.display()
                )
            }
        }
        RecordingConfigError::NotObject { path } => {
            if ru {
                format!(
                    "конфигурация {} должна содержать JSON-объект ({{ ... }})",
                    path.display()
                )
            } else {
                format!(
                    "configuration file {} must contain a JSON object ({{ ... }})",
                    path.display()
                )
            }
        }
        RecordingConfigError::InvalidSection { path, section } => {
            if ru {
                format!(
                    "поле «{section}» в конфигурации {} должно быть JSON-объектом",
                    path.display()
                )
            } else {
                format!(
                    "\"{section}\" in configuration file {} must be a JSON object",
                    path.display()
                )
            }
        }
        RecordingConfigError::InvalidEnabledFlag { path, section } => {
            if ru {
                format!(
                    "поле «{section}.enabled» в конфигурации {} должно быть true или false",
                    path.display()
                )
            } else {
                format!(
                    "\"{section}.enabled\" in configuration file {} must be true or false",
                    path.display()
                )
            }
        }
        RecordingConfigError::InvalidDataDir { path } => {
            if ru {
                format!(
                    "поле «data_dir» в конфигурации {} должно быть строкой с путём",
                    path.display()
                )
            } else {
                format!(
                    "\"data_dir\" in configuration file {} must be a string path",
                    path.display()
                )
            }
        }
        RecordingConfigError::PlaintextPasswordForbidden { path } => {
            if ru {
                format!(
                    "в файле конфигурации {} найден открытый пароль («encryption.password»), \
                     что запрещено политикой безопасности. Откройте «Настройки → Модули → \
                     Запись сеансов», чтобы перенести пароль в системное хранилище ключей или \
                     удалить это поле из файла",
                    path.display()
                )
            } else {
                format!(
                    "configuration file {} contains a plaintext \"encryption.password\", which \
                     is not allowed. Open Preferences → Plugins → Session recording to move the \
                     password to the system keyring or remove it from the file",
                    path.display()
                )
            }
        }
    }
}

pub fn format_missing_password_error(config_path: &Path) -> String {
    if crate::i18n::is_russian() {
        format!(
            "для шифрования записей (настроено в {}) не задан пароль. Сохраните пароль в \
             «Настройки → Модули → Запись сеансов» (в системное хранилище ключей) или задайте \
             переменную KORTERM_RECORDINGS_PASSWORD",
            config_path.display()
        )
    } else {
        format!(
            "recording encryption is enabled in {}, but no password is set. Save one in \
             Preferences → Plugins → Session recording (system keyring) or set \
             KORTERM_RECORDINGS_PASSWORD",
            config_path.display()
        )
    }
}

pub fn format_keyring_error(config_path: &Path, why: &str) -> String {
    if crate::i18n::is_russian() {
        format!(
            "для шифрования записей (настроено в {}) не удалось получить пароль из системного \
             хранилища ключей: {why}. Разблокируйте хранилище ключей или задайте переменную \
             KORTERM_RECORDINGS_PASSWORD",
            config_path.display()
        )
    } else {
        format!(
            "recording encryption is enabled in {}, but the system keyring could not be read: \
             {why}. Unlock the keyring or set KORTERM_RECORDINGS_PASSWORD",
            config_path.display()
        )
    }
}

fn pane_record_error(detail: &str) -> String {
    if crate::i18n::is_russian() {
        format!("Не удалось записать эту панель: {detail}")
    } else {
        format!("Cannot record this pane: {detail}")
    }
}

fn format_start_error(err: &std::io::Error) -> String {
    if let Some(config_err) = err
        .get_ref()
        .and_then(|e| e.downcast_ref::<RecordingConfigError>())
    {
        return format_config_error(config_err);
    }
    if err
        .get_ref()
        .and_then(|e| e.downcast_ref::<korterm_record::MissingRecordingPasswordError>())
        .is_some()
    {
        return format_missing_password_error(&korterm_record::config_file());
    }
    err.to_string()
}

fn fail_needing_panes(
    t: &mut Terminal,
    enabled: bool,
    all: bool,
    sessions: &HashSet<usize>,
    detail: &str,
) -> SyncOutcome {
    let mut errors = Vec::new();
    for_each_tab(t, |ws, tab| {
        let wanted = recording_wanted(
            enabled,
            all,
            sessions.contains(&ws),
            tab.record,
            tab.playback || tab.pending_ssh.is_some(),
        );
        if !wanted {
            return;
        }
        for pane in &mut tab.panes {
            if pane.recorder.is_none() && !pane.record_failed {
                pane.record_failed = true;
                errors.push(pane_record_error(detail));
            }
        }
    });
    SyncOutcome {
        errors,
        needs_keyring_lookup: false,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SyncKeyringResolution {
    Ready(Option<Zeroizing<String>>),
    NeedsLookup,
    WaitLookup,
    Error(String),
}

fn resolve_sync_keyring(settings: &korterm_record::RecordingSettings) -> SyncKeyringResolution {
    if !settings.encrypted || settings.has_env_password {
        return SyncKeyringResolution::Ready(None);
    }
    let cached = KEYRING_PASSWORD.with(|state| state.borrow().clone());
    match cached {
        KeyringPasswordState::Unchecked => SyncKeyringResolution::NeedsLookup,
        KeyringPasswordState::Loading => SyncKeyringResolution::WaitLookup,
        KeyringPasswordState::Loaded(None) => {
            SyncKeyringResolution::Error(format_missing_password_error(&settings.config_path))
        }
        KeyringPasswordState::Failed(why) => {
            SyncKeyringResolution::Error(format_keyring_error(&settings.config_path, &why))
        }
        KeyringPasswordState::Loaded(Some(pw)) => SyncKeyringResolution::Ready(Some(pw)),
    }
}

/// Starts a recorder for every pane that should be recorded and has none, and stops those of
/// panes that should not. A pane whose recording failed is not tried again until it stops being
/// covered (or settings/keyring change via `retry`), so a failure is reported once.
pub fn sync(t: &mut Terminal) -> SyncOutcome {
    let enabled = t.settings.session_recording;
    if !enabled {
        // Turning the plugin off ends every recording and forgets what was switched on.
        set_record_all(false);
        t.recorded_sessions.clear();
        clear_keyring_password();
    }
    let all = enabled && (t.settings.record_always || record_all());
    let sessions = t.recorded_sessions.clone();
    let mut need_start = false;
    for_each_tab(t, |ws, tab| {
        if !enabled {
            tab.record = false;
        }
        let wanted = recording_wanted(
            enabled,
            all,
            sessions.contains(&ws),
            tab.record,
            tab.playback || tab.pending_ssh.is_some(),
        );
        for pane in &mut tab.panes {
            if !wanted {
                stop(pane);
                pane.record_failed = false;
            } else if pane.recorder.is_none() && !pane.record_failed {
                need_start = true;
            }
        }
    });

    if !need_start {
        return SyncOutcome::default();
    }

    let settings = match korterm_record::inspect_config() {
        Ok(settings) => settings,
        Err(err) => {
            let detail = format_config_error(&err);
            return fail_needing_panes(t, enabled, all, &sessions, &detail);
        }
    };

    let password = match resolve_sync_keyring(&settings) {
        SyncKeyringResolution::NeedsLookup => {
            return SyncOutcome {
                errors: Vec::new(),
                needs_keyring_lookup: true,
            };
        }
        SyncKeyringResolution::WaitLookup => return SyncOutcome::default(),
        SyncKeyringResolution::Error(detail) => {
            return fail_needing_panes(t, enabled, all, &sessions, &detail);
        }
        SyncKeyringResolution::Ready(pw) => pw,
    };

    let mut errors = Vec::new();
    for_each_tab(t, |ws, tab| {
        let wanted = recording_wanted(
            enabled,
            all,
            sessions.contains(&ws),
            tab.record,
            tab.playback || tab.pending_ssh.is_some(),
        );
        if !wanted {
            return;
        }
        let pinned_ssh = tab.ssh_pinned.then(|| tab.ssh.clone()).flatten();
        for pane in &mut tab.panes {
            if pane.recorder.is_some() || pane.record_failed {
                continue;
            }
            repair_once(password.clone());
            // A tab opened from the SSH panel runs ssh itself; it is its first pane.
            let destination = pane
                .session
                .ssh_destination()
                .or_else(|| (pane.id == 0).then(|| pinned_ssh.clone()).flatten());
            match Recorder::start_with_password(
                &label_for(destination.as_deref()),
                &next_tty_name(),
                password.clone(),
            ) {
                Ok(recorder) => {
                    pane.session.set_output_tap(Some(recorder.tap()));
                    pane.recorder = Some(recorder);
                }
                Err(err) => {
                    pane.record_failed = true;
                    errors.push(pane_record_error(&format_start_error(&err)));
                }
            }
        }
    });
    SyncOutcome {
        errors,
        needs_keyring_lookup: false,
    }
}

/// Lets the panes whose recording failed try again at the next `sync`: after a setting or a
/// switch was changed.
pub fn retry(t: &mut Terminal) {
    for_each_tab(t, |_, tab| {
        for pane in &mut tab.panes {
            pane.record_failed = false;
        }
    });
}

/// Ends every recording of `t`, for the end of the process. The taps stay set: a pane whose
/// program just exited (the last shell, which is what made KorTerm quit) may still have output
/// on its way, and the recorder takes it until the output goes quiet.
pub fn stop_all(t: &mut Terminal) {
    for_each_tab(t, |_, tab| {
        for pane in &mut tab.panes {
            pane.recorder = None;
        }
    });
}

/// Stops the recordings that failed while running, such as from a full disk, and returns why.
pub fn failures(t: &mut Terminal) -> Vec<String> {
    let mut errors = Vec::new();
    for_each_tab(t, |_, tab| {
        for pane in &mut tab.panes {
            if let Some(why) = pane.recorder.as_ref().and_then(Recorder::failure) {
                stop(pane);
                pane.record_failed = true;
                errors.push(why);
            }
        }
    });
    errors
}

/// Ends a pane's recording. The tap goes first, so the recorder sees its input close and ends
/// at once instead of waiting for the output to go quiet.
fn stop(pane: &mut Pane) {
    if pane.recorder.is_some() {
        pane.session.set_output_tap(None);
        pane.recorder = None;
    }
}

fn recording_wanted(enabled: bool, all: bool, session: bool, tab: bool, playback: bool) -> bool {
    !playback && enabled && (all || session || tab)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn playback_is_excluded_from_every_recording_scope() {
        for enabled in [false, true] {
            for all in [false, true] {
                for session in [false, true] {
                    for tab in [false, true] {
                        assert!(!recording_wanted(enabled, all, session, tab, true));
                        assert_eq!(
                            recording_wanted(enabled, all, session, tab, false),
                            enabled && (all || session || tab)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn format_config_error_covers_every_variant_with_path_and_no_secret() {
        let path = PathBuf::from("/tmp/korterm-test/recordings/config.json");
        let dummy_secret = "not-a-real-secret-123";
        let errors = [
            RecordingConfigError::ReadFailed {
                path: path.clone(),
                reason: "permission denied".into(),
            },
            RecordingConfigError::Symlink { path: path.clone() },
            RecordingConfigError::InvalidJson {
                path: path.clone(),
                reason: "EOF".into(),
            },
            RecordingConfigError::NotObject { path: path.clone() },
            RecordingConfigError::InvalidSection {
                path: path.clone(),
                section: "encryption",
            },
            RecordingConfigError::InvalidEnabledFlag {
                path: path.clone(),
                section: "compression",
            },
            RecordingConfigError::InvalidDataDir { path: path.clone() },
            RecordingConfigError::PlaintextPasswordForbidden { path: path.clone() },
        ];
        for err in &errors {
            let formatted = format_config_error(err);
            assert!(
                formatted.contains(&path.display().to_string()),
                "missing path in {formatted}"
            );
            assert!(!formatted.contains(dummy_secret));
        }
    }

    #[test]
    fn keyring_cache_transitions_and_stale_generation_rejection() {
        clear_keyring_password();
        let gen1 = bump_keyring_generation();
        KEYRING_PASSWORD.with(|state| *state.borrow_mut() = KeyringPasswordState::Loading);

        // User saves a password directly; generation advances so older async result is ignored.
        set_cached_keyring_password(Some(Zeroizing::new("new-keyring-pw".into())));
        assert!(!finish_keyring_lookup(gen1, Ok(None)));
        KEYRING_PASSWORD.with(|state| {
            assert!(matches!(
                &*state.borrow(),
                KeyringPasswordState::Loaded(Some(pw)) if pw.as_str() == "new-keyring-pw"
            ));
        });

        // Empty secrets normalize to None, and retry_keyring_if_missing resets Failed/Loaded(None).
        set_cached_keyring_password(Some(Zeroizing::new(String::new())));
        KEYRING_PASSWORD.with(|state| {
            assert!(matches!(
                &*state.borrow(),
                KeyringPasswordState::Loaded(None)
            ));
        });
        retry_keyring_if_missing();
        KEYRING_PASSWORD.with(|state| {
            assert!(matches!(&*state.borrow(), KeyringPasswordState::Unchecked));
        });

        let gen2 = bump_keyring_generation();
        KEYRING_PASSWORD.with(|state| *state.borrow_mut() = KeyringPasswordState::Loading);
        assert!(finish_keyring_lookup(gen2, Err("locked".into())));
        KEYRING_PASSWORD.with(|state| {
            assert!(matches!(
                &*state.borrow(),
                KeyringPasswordState::Failed(msg) if msg == "locked"
            ));
        });
        retry_keyring_if_missing();
        KEYRING_PASSWORD.with(|state| {
            assert!(matches!(&*state.borrow(), KeyringPasswordState::Unchecked));
        });
        assert_eq!(cached_keyring_has_password(), None);
    }

    #[test]
    fn resolve_sync_keyring_covers_all_encrypted_states_and_messages() {
        let path = PathBuf::from("/tmp/korterm-test/recordings/config.json");
        let missing_msg = format_missing_password_error(&path);
        assert!(missing_msg.contains(&path.display().to_string()));
        let keyring_msg = format_keyring_error(&path, "dbus locked");
        assert!(keyring_msg.contains(&path.display().to_string()));
        assert!(keyring_msg.contains("dbus locked"));

        clear_keyring_password();
        let plain = korterm_record::RecordingSettings {
            config_path: path.clone(),
            encrypted: false,
            compressed: true,
            data_dir: None,
            has_env_password: false,
        };
        assert_eq!(
            resolve_sync_keyring(&plain),
            SyncKeyringResolution::Ready(None)
        );

        let enc_env = korterm_record::RecordingSettings {
            config_path: path.clone(),
            encrypted: true,
            compressed: true,
            data_dir: None,
            has_env_password: true,
        };
        assert_eq!(
            resolve_sync_keyring(&enc_env),
            SyncKeyringResolution::Ready(None)
        );

        let enc_keyring = korterm_record::RecordingSettings {
            config_path: path,
            encrypted: true,
            compressed: true,
            data_dir: None,
            has_env_password: false,
        };
        assert_eq!(
            resolve_sync_keyring(&enc_keyring),
            SyncKeyringResolution::NeedsLookup
        );

        let gen = bump_keyring_generation();
        KEYRING_PASSWORD.with(|state| *state.borrow_mut() = KeyringPasswordState::Loading);
        assert_eq!(
            resolve_sync_keyring(&enc_keyring),
            SyncKeyringResolution::WaitLookup
        );

        assert!(finish_keyring_lookup(gen, Ok(None)));
        assert_eq!(cached_keyring_has_password(), Some(false));
        assert!(matches!(
            resolve_sync_keyring(&enc_keyring),
            SyncKeyringResolution::Error(msg) if msg == missing_msg
        ));

        retry_keyring_if_missing();
        let gen2 = bump_keyring_generation();
        KEYRING_PASSWORD.with(|state| *state.borrow_mut() = KeyringPasswordState::Loading);
        assert!(finish_keyring_lookup(gen2, Err("dbus locked".into())));
        assert!(matches!(
            resolve_sync_keyring(&enc_keyring),
            SyncKeyringResolution::Error(msg) if msg == keyring_msg
        ));

        set_cached_keyring_password(Some(Zeroizing::new("secret".into())));
        assert_eq!(cached_keyring_has_password(), Some(true));
        match resolve_sync_keyring(&enc_keyring) {
            SyncKeyringResolution::Ready(Some(pw)) => assert_eq!(pw.as_str(), "secret"),
            other => panic!("expected Ready(Some), got {other:?}"),
        }
    }
}
