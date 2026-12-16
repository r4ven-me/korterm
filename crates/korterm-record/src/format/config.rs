//! KorTerm's private recording storage and encryption/compression configuration.
//! The archive format is compatible with korecord, but paths and settings are independent.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rand::Rng;
use zeroize::Zeroize;

const MAX_CONFIG_BYTES: u64 = 1 << 20;

fn non_empty_abs_env(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os(name).map(PathBuf::from)?;
    (!path.as_os_str().is_empty() && path.is_absolute()).then_some(path)
}

fn home_dir() -> Option<PathBuf> {
    non_empty_abs_env("HOME")
}

pub(crate) fn config_base() -> PathBuf {
    non_empty_abs_env("XDG_CONFIG_HOME")
        .or_else(|| home_dir().map(|home| home.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_dir() -> PathBuf {
    config_base().join("korterm").join("recordings")
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordingConfigError {
    ReadFailed {
        path: PathBuf,
        reason: String,
    },
    Symlink {
        path: PathBuf,
    },
    InvalidJson {
        path: PathBuf,
        reason: String,
    },
    NotObject {
        path: PathBuf,
    },
    InvalidSection {
        path: PathBuf,
        section: &'static str,
    },
    InvalidEnabledFlag {
        path: PathBuf,
        section: &'static str,
    },
    InvalidDataDir {
        path: PathBuf,
    },
    PlaintextPasswordForbidden {
        path: PathBuf,
    },
}

impl RecordingConfigError {
    pub fn into_io_error(self) -> io::Error {
        let kind = match self {
            Self::InvalidJson { .. }
            | Self::NotObject { .. }
            | Self::InvalidSection { .. }
            | Self::InvalidEnabledFlag { .. }
            | Self::InvalidDataDir { .. }
            | Self::PlaintextPasswordForbidden { .. } => io::ErrorKind::InvalidData,
            Self::ReadFailed { .. } | Self::Symlink { .. } => io::ErrorKind::Other,
        };
        io::Error::new(kind, self)
    }
}

impl fmt::Display for RecordingConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadFailed { path, reason } => write!(
                f,
                "could not read recording configuration {}: {reason}",
                path.display()
            ),
            Self::Symlink { path } => write!(
                f,
                "refused symlink in recording configuration path {}",
                path.display()
            ),
            Self::InvalidJson { path, reason } => write!(
                f,
                "invalid JSON in recording configuration {}: {reason}",
                path.display()
            ),
            Self::NotObject { path } => write!(
                f,
                "recording configuration {} must contain a JSON object",
                path.display()
            ),
            Self::InvalidSection { path, section } => write!(
                f,
                "\"{section}\" in recording configuration {} must be a JSON object",
                path.display()
            ),
            Self::InvalidEnabledFlag { path, section } => write!(
                f,
                "\"{section}.enabled\" in recording configuration {} must be true or false",
                path.display()
            ),
            Self::InvalidDataDir { path } => write!(
                f,
                "\"data_dir\" in recording configuration {} must be a string path",
                path.display()
            ),
            Self::PlaintextPasswordForbidden { path } => write!(
                f,
                "recording configuration {} contains a plaintext \"encryption.password\", which \
                 is not allowed (move or remove it in Preferences → Plugins → Session recording, \
                 or edit the file and use the keyring or KORTERM_RECORDINGS_PASSWORD)",
                path.display()
            ),
        }
    }
}

impl std::error::Error for RecordingConfigError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingSettings {
    pub config_path: PathBuf,
    pub encrypted: bool,
    pub compressed: bool,
    pub data_dir: Option<PathBuf>,
    pub has_env_password: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyPasswordKind {
    None,
    Secret,
    InvalidValue,
}

pub enum LegacyPassword {
    None,
    Secret(zeroize::Zeroizing<String>),
    InvalidValue,
}

fn classify_open_error(path: &Path, err: &io::Error) -> RecordingConfigError {
    if err.raw_os_error() == Some(libc::ELOOP)
        || std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
        || err.to_string().contains("symlink")
    {
        RecordingConfigError::Symlink {
            path: path.to_path_buf(),
        }
    } else {
        RecordingConfigError::ReadFailed {
            path: path.to_path_buf(),
            reason: err.to_string(),
        }
    }
}

fn zeroize_json_password(value: &mut serde_json::Value) {
    if let Some(serde_json::Value::String(secret)) = value
        .get_mut("encryption")
        .and_then(|section| section.get_mut("password"))
    {
        secret.zeroize();
    }
}

fn read_config_bytes(
    path: &Path,
) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, RecordingConfigError> {
    let boundary = match super::boundary::Parent::open(path) {
        Ok(boundary) => boundary,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(RecordingConfigError::Symlink {
                    path: path.to_path_buf(),
                });
            }
            return Ok(None);
        }
        Err(err) => return Err(classify_open_error(path, &err)),
    };
    let anchored = boundary.path();
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&anchored)
    {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(classify_open_error(path, &err)),
    };
    let meta = file
        .metadata()
        .map_err(|err| RecordingConfigError::ReadFailed {
            path: path.to_path_buf(),
            reason: err.to_string(),
        })?;
    if !meta.is_file() {
        return Err(RecordingConfigError::ReadFailed {
            path: path.to_path_buf(),
            reason: "not a regular file".to_string(),
        });
    }
    if meta.len() > MAX_CONFIG_BYTES {
        return Err(RecordingConfigError::ReadFailed {
            path: path.to_path_buf(),
            reason: "configuration file exceeds 1 MiB limit".to_string(),
        });
    }
    let cap = usize::try_from(meta.len().min(MAX_CONFIG_BYTES))
        .unwrap_or(0)
        .saturating_add(1);
    let mut data = zeroize::Zeroizing::new(Vec::with_capacity(cap));
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|err| RecordingConfigError::ReadFailed {
            path: path.to_path_buf(),
            reason: err.to_string(),
        })?;
    if data.len() as u64 > MAX_CONFIG_BYTES {
        return Err(RecordingConfigError::ReadFailed {
            path: path.to_path_buf(),
            reason: "configuration file exceeds 1 MiB limit".to_string(),
        });
    }
    Ok(Some(data))
}

fn parse_and_validate_config(
    path: &Path,
    allow_legacy_password: bool,
) -> Result<serde_json::Value, RecordingConfigError> {
    let Some(mut bytes) = read_config_bytes(path)? else {
        return Ok(serde_json::json!({}));
    };
    let raw = std::mem::take(&mut *bytes);
    let text = match String::from_utf8(raw) {
        Ok(text) => zeroize::Zeroizing::new(text),
        Err(err) => {
            let reason = err.utf8_error().to_string();
            let mut invalid = err.into_bytes();
            invalid.zeroize();
            return Err(RecordingConfigError::ReadFailed {
                path: path.to_path_buf(),
                reason,
            });
        }
    };
    let mut value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| RecordingConfigError::InvalidJson {
            path: path.to_path_buf(),
            reason: err.to_string(),
        })?;
    if !value.is_object() {
        return Err(RecordingConfigError::NotObject {
            path: path.to_path_buf(),
        });
    }
    for section in ["encryption", "compression"] {
        if let Some(settings) = value.get(section) {
            if !settings.is_object() {
                zeroize_json_password(&mut value);
                return Err(RecordingConfigError::InvalidSection {
                    path: path.to_path_buf(),
                    section,
                });
            }
            if settings.get("enabled").is_some_and(|v| !v.is_boolean()) {
                zeroize_json_password(&mut value);
                return Err(RecordingConfigError::InvalidEnabledFlag {
                    path: path.to_path_buf(),
                    section,
                });
            }
        }
    }
    if value.get("data_dir").is_some_and(|v| !v.is_string()) {
        zeroize_json_password(&mut value);
        return Err(RecordingConfigError::InvalidDataDir {
            path: path.to_path_buf(),
        });
    }
    if !allow_legacy_password
        && value
            .get("encryption")
            .and_then(|v| v.get("password"))
            .is_some()
    {
        zeroize_json_password(&mut value);
        return Err(RecordingConfigError::PlaintextPasswordForbidden {
            path: path.to_path_buf(),
        });
    }
    Ok(value)
}

pub(crate) fn checked_config() -> io::Result<serde_json::Value> {
    parse_and_validate_config(&config_file(), false).map_err(RecordingConfigError::into_io_error)
}

fn load_config() -> serde_json::Value {
    checked_config().unwrap_or_else(|_| serde_json::json!({"encryption": {"enabled": true}}))
}

fn write_config_atomic(path: &Path, value: &serde_json::Value) -> Result<(), RecordingConfigError> {
    let parent_dir = path.parent().unwrap_or(Path::new("."));
    make_private_dirs(parent_dir).map_err(|err| classify_open_error(parent_dir, &err))?;
    let boundary =
        super::boundary::Parent::open(path).map_err(|err| classify_open_error(path, &err))?;
    let anchored = boundary.path();
    let name = anchored.file_name().unwrap_or_default().to_string_lossy();
    let mut suffix = [0u8; 8];
    rand::rng().fill_bytes(&mut suffix);
    let temp = anchored.with_file_name(format!(
        "{name}.tmp.{}.{:016x}",
        std::process::id(),
        u64::from_le_bytes(suffix)
    ));
    let mut text =
        serde_json::to_string_pretty(value).map_err(|err| RecordingConfigError::InvalidJson {
            path: path.to_path_buf(),
            reason: err.to_string(),
        })?;
    text.push('\n');
    let write_res = (|| -> io::Result<()> {
        let mut file = create_private_new(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &anchored)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_res.map_err(|err| classify_open_error(path, &err))
}

pub fn inspect_config() -> Result<RecordingSettings, RecordingConfigError> {
    let config_path = config_file();
    let value = parse_and_validate_config(&config_path, false)?;
    let encrypted = value
        .get("encryption")
        .and_then(|v| v.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let compressed = value
        .get("compression")
        .and_then(|v| v.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let data_dir = value
        .get("data_dir")
        .and_then(|v| v.as_str())
        .map(PathBuf::from);
    Ok(RecordingSettings {
        config_path,
        encrypted,
        compressed,
        data_dir,
        has_env_password: env_password().is_some(),
    })
}

pub fn set_encryption_enabled(enabled: bool) -> Result<(), RecordingConfigError> {
    let path = config_file();
    let mut value = parse_and_validate_config(&path, false)?;
    let root = value
        .as_object_mut()
        .ok_or_else(|| RecordingConfigError::NotObject { path: path.clone() })?;
    let encryption = root
        .entry("encryption")
        .or_insert_with(|| serde_json::json!({}));
    let encryption_obj =
        encryption
            .as_object_mut()
            .ok_or_else(|| RecordingConfigError::InvalidSection {
                path: path.clone(),
                section: "encryption",
            })?;
    encryption_obj.insert("enabled".to_string(), serde_json::Value::Bool(enabled));
    write_config_atomic(&path, &value)
}

pub fn inspect_legacy_password_kind() -> Result<LegacyPasswordKind, RecordingConfigError> {
    let mut value = parse_and_validate_config(&config_file(), true)?;
    let kind = match value.get("encryption").and_then(|v| v.get("password")) {
        None => LegacyPasswordKind::None,
        Some(serde_json::Value::String(secret)) if !secret.is_empty() => LegacyPasswordKind::Secret,
        Some(_) => LegacyPasswordKind::InvalidValue,
    };
    zeroize_json_password(&mut value);
    Ok(kind)
}

pub fn read_legacy_password() -> Result<LegacyPassword, RecordingConfigError> {
    let mut value = parse_and_validate_config(&config_file(), true)?;
    let result = match value.get("encryption").and_then(|v| v.get("password")) {
        None => LegacyPassword::None,
        Some(serde_json::Value::String(secret)) if !secret.is_empty() => {
            LegacyPassword::Secret(zeroize::Zeroizing::new(secret.clone()))
        }
        Some(_) => LegacyPassword::InvalidValue,
    };
    zeroize_json_password(&mut value);
    Ok(result)
}

pub fn strip_legacy_password(set_enabled: Option<bool>) -> Result<(), RecordingConfigError> {
    let path = config_file();
    let mut value = parse_and_validate_config(&path, true)?;
    if let Some(enc) = value
        .get_mut("encryption")
        .and_then(|section| section.as_object_mut())
    {
        if let Some(serde_json::Value::String(mut removed)) = enc.remove("password") {
            removed.zeroize();
        }
        if let Some(enabled) = set_enabled {
            enc.insert("enabled".to_string(), serde_json::Value::Bool(enabled));
        }
    } else if let Some(enabled) = set_enabled {
        if let Some(root) = value.as_object_mut() {
            root.insert(
                "encryption".to_string(),
                serde_json::json!({ "enabled": enabled }),
            );
        }
    }
    write_config_atomic(&path, &value)
}

/// `mkdir -p`, with every directory it creates private to the owner (0700) from the moment it
/// exists — the mode is set by the `mkdir` call itself, not by a `chmod` just after, so there is
/// no instant where a new directory is more open than this. Directories that already exist are
/// left as they are, with whatever permissions they already have.
pub fn make_private_dirs(path: &Path) -> io::Result<()> {
    super::boundary::directory(path, true).map(|_| ())
}

/// Opens `path` for writing, created (or truncated) as a file only its owner can read (0600),
/// set at creation rather than by a `chmod` after, so it is never readable by others even
/// briefly — a recording holds whatever a terminal showed.
pub fn create_private(path: &Path) -> io::Result<File> {
    let boundary = super::boundary::Parent::open(path)?;
    let anchored = boundary.path();
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(anchored)
}

/// Like `create_private`, but fails if the file exists, so a recording never empties another's.
pub fn create_private_new(path: &Path) -> io::Result<File> {
    let boundary = super::boundary::Parent::open(path)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(boundary.path())
}

/// Root directory: `$KORTERM_RECORDINGS_DATA_DIR`, else this plugin's `config.json`'s
/// `data_dir`, else `$XDG_DATA_HOME/korterm/recordings`.
pub fn data_dir() -> PathBuf {
    if let Some(over) = std::env::var_os("KORTERM_RECORDINGS_DATA_DIR") {
        return PathBuf::from(over);
    }
    if let Some(configured) = load_config().get("data_dir").and_then(|v| v.as_str()) {
        return PathBuf::from(configured);
    }
    let base = non_empty_abs_env("XDG_DATA_HOME")
        .or_else(|| home_dir().map(|home| home.join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("korterm").join("recordings")
}

pub fn db_path() -> PathBuf {
    data_dir().join("index.db")
}

/// Reads `$KORTERM_RECORDINGS_PASSWORD` when set and non-empty.
pub fn env_password() -> Option<zeroize::Zeroizing<String>> {
    if let Ok(env) = std::env::var("KORTERM_RECORDINGS_PASSWORD") {
        if !env.is_empty() {
            return Some(zeroize::Zeroizing::new(env));
        }
    }
    None
}

/// A password to try from `$KORTERM_RECORDINGS_PASSWORD`.
/// Recording fails closed when encryption is enabled without an available password.
pub fn resolve_password() -> Option<zeroize::Zeroizing<String>> {
    resolve_password_from(&checked_config().ok()?)
}

pub(crate) fn resolve_password_from(
    _settings: &serde_json::Value,
) -> Option<zeroize::Zeroizing<String>> {
    env_password()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "korterm-record-config-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn invalid_existing_config_refuses_recording_without_creating_files() {
        let sb = super::super::test_support::Sandbox::new("invalid-config");
        make_private_dirs(&config_dir()).unwrap();
        for text in [
            "{",
            "null",
            "[]",
            r#"{"encryption":{"enabled":"true"}}"#,
            r#"{"encryption":false}"#,
            r#"{"data_dir":42}"#,
            r#"{"encryption":{"password":"plaintext"}}"#,
        ] {
            fs::write(config_file(), text).unwrap();
            assert!(crate::Recorder::start("test", "tty").is_err(), "{text}");
            assert_eq!(fs::read_dir(&sb.dir).unwrap().count(), 0);
        }
        fs::remove_file(config_file()).unwrap();
        assert!(checked_config().is_ok());
        fs::create_dir(config_file()).unwrap();
        assert!(crate::Recorder::start("test", "tty").is_err());
    }

    #[test]
    fn make_private_dirs_creates_only_the_missing_ones_as_0700() {
        let root = scratch("dirs");
        let path = root.join("a").join("b").join("c");
        make_private_dirs(&path).unwrap();
        for p in [root.join("a"), root.join("a").join("b"), path.clone()] {
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
    }

    #[test]
    fn create_private_is_0600_for_a_new_file() {
        let path = scratch("private").join("f");
        {
            let mut f = create_private(&path).unwrap();
            f.write_all(b"new").unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn create_private_truncates_an_existing_file() {
        // The mode only takes effect when the file is actually created, the same as Python's
        // os.open(..., O_CREAT, 0o600) — every caller here only ever uses a fresh temp name
        // (see archive.rs's write_members), never a path that could already exist differently.
        let path = scratch("truncate").join("f");
        fs::write(&path, "old content, long enough to matter").unwrap();
        {
            let mut f = create_private(&path).unwrap();
            f.write_all(b"new").unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn default_paths_use_korterm_namespace_without_legacy_passwords() {
        let sb = super::super::test_support::Sandbox::new("namespaces");
        let root = sb.dir.parent().unwrap();
        unsafe {
            std::env::remove_var("KORTERM_RECORDINGS_DATA_DIR");
            std::env::set_var("KORECORD_DATA_DIR", root.join("legacy"));
            std::env::set_var("KORECORD_PASSWORD", "legacy-secret");
        }
        assert_eq!(
            config_file(),
            root.join("config/korterm/recordings/config.json")
        );
        assert_eq!(data_dir(), root.join("xdg-data/korterm/recordings"));
        assert_eq!(db_path(), data_dir().join("index.db"));
        assert!(resolve_password().is_none());
        unsafe {
            std::env::remove_var("XDG_CONFIG_HOME");
            std::env::remove_var("XDG_DATA_HOME");
        }
        assert_eq!(
            config_file(),
            root.join("home/.config/korterm/recordings/config.json")
        );
        assert_eq!(
            data_dir(),
            root.join("home/.local/share/korterm/recordings")
        );
    }

    #[test]
    fn password_is_read_only_from_environment() {
        let _sb = super::super::test_support::Sandbox::new("own-settings");
        make_private_dirs(&config_dir()).unwrap();
        let settings = serde_json::json!({
            "encryption": {"enabled": true},
            "compression": {"enabled": false}
        });
        fs::write(config_file(), settings.to_string()).unwrap();
        assert_eq!(checked_config().unwrap(), settings);
        assert!(resolve_password().is_none());
        unsafe {
            std::env::set_var("KORECORD_PASSWORD", "ignored-legacy-secret");
            std::env::set_var("KORTERM_RECORDINGS_PASSWORD", "own-env-secret");
        }
        assert_eq!(
            resolve_password().as_deref().map(|v| v.as_str()),
            Some("own-env-secret")
        );
        unsafe {
            std::env::remove_var("KORTERM_RECORDINGS_PASSWORD");
        }
        assert_eq!(resolve_password().as_deref().map(|v| v.as_str()), None);
    }

    #[test]
    fn legacy_recordings_and_configuration_stay_untouched() {
        use super::super::index;
        let sb = super::super::test_support::Sandbox::new("legacy-isolation");
        let root = sb.dir.parent().unwrap();
        let legacy = root.join("legacy");
        // Build a synthetic old shared store, never a user's actual korec directory.
        unsafe {
            std::env::set_var("KORTERM_RECORDINGS_DATA_DIR", &legacy);
        }
        let conn = index::connect().unwrap();
        let legacy_rec = legacy.join("legacy.rec");
        let legacy_raw = legacy.join("legacy.cast");
        fs::write(&legacy_raw, "untouched legacy output").unwrap();
        index::insert_pending_session(
            &conn,
            "2026-01-01T00:00:00",
            None,
            Some("legacy-host"),
            Some("legacy-tty"),
            &legacy_rec.to_string_lossy(),
            0,
            false,
            false,
        )
        .unwrap();
        let session = index::list_sessions(&conn).unwrap().remove(0);
        drop(conn);
        let legacy_index = fs::read(legacy.join("index.db")).unwrap();
        let legacy_config_dir = root.join("config/korecord");
        fs::create_dir_all(&legacy_config_dir).unwrap();
        let legacy_config = serde_json::json!({
            "data_dir": legacy, "encryption": {"enabled": true, "password": "legacy-secret"}
        })
        .to_string();
        fs::write(legacy_config_dir.join("config.json"), &legacy_config).unwrap();
        unsafe {
            std::env::set_var("KORTERM_RECORDINGS_DATA_DIR", &sb.dir);
            std::env::set_var("KORECORD_DATA_DIR", &legacy);
            std::env::set_var("KORECORD_PASSWORD", "legacy-env-secret");
        }
        assert_eq!(checked_config().unwrap(), serde_json::json!({}));
        assert!(crate::list_sessions().unwrap().is_empty());
        assert!(crate::read_session_output(&session, None).is_err());
        assert!(crate::delete_session(&session, true).is_err());
        assert!(crate::repair_orphaned_sessions().is_empty());
        let recorder = crate::Recorder::start("korterm-only", "test-tty").unwrap();
        drop(recorder);
        assert!(crate::wait_for_writers(std::time::Duration::from_secs(5)));
        let own_sessions = crate::list_sessions().unwrap();
        assert!(own_sessions.iter().all(|s| s.path.starts_with(&sb.dir)));
        assert_eq!(fs::read(legacy.join("index.db")).unwrap(), legacy_index);
        assert_eq!(
            fs::read_to_string(&legacy_raw).unwrap(),
            "untouched legacy output"
        );
        assert!(!legacy_rec.exists());
        assert_eq!(
            fs::read_to_string(legacy_config_dir.join("config.json")).unwrap(),
            legacy_config
        );
    }

    #[test]
    fn data_dir_follows_the_env_var_override() {
        let sb = super::super::test_support::Sandbox::new("datadir");
        assert_eq!(data_dir(), sb.dir);
    }

    #[test]
    fn inspect_config_reports_each_error_variant_and_refuses_symlinks() {
        use std::os::unix::fs::symlink;
        let _sb = super::super::test_support::Sandbox::new("config-errors");
        let path = config_file();

        let defaults = inspect_config().unwrap();
        assert_eq!(
            defaults,
            RecordingSettings {
                config_path: path.clone(),
                encrypted: false,
                compressed: true,
                data_dir: None,
                has_env_password: false,
            }
        );

        make_private_dirs(&config_dir()).unwrap();

        fs::write(&path, "{").unwrap();
        assert!(matches!(
            inspect_config(),
            Err(RecordingConfigError::InvalidJson { .. })
        ));

        fs::write(&path, "[]").unwrap();
        assert_eq!(
            inspect_config(),
            Err(RecordingConfigError::NotObject { path: path.clone() })
        );

        fs::write(&path, r#"{"encryption":false}"#).unwrap();
        assert_eq!(
            inspect_config(),
            Err(RecordingConfigError::InvalidSection {
                path: path.clone(),
                section: "encryption"
            })
        );

        fs::write(&path, r#"{"compression":[]}"#).unwrap();
        assert_eq!(
            inspect_config(),
            Err(RecordingConfigError::InvalidSection {
                path: path.clone(),
                section: "compression"
            })
        );

        fs::write(&path, r#"{"encryption":{"enabled":"yes"}}"#).unwrap();
        assert_eq!(
            inspect_config(),
            Err(RecordingConfigError::InvalidEnabledFlag {
                path: path.clone(),
                section: "encryption"
            })
        );

        fs::write(&path, r#"{"data_dir":123}"#).unwrap();
        assert_eq!(
            inspect_config(),
            Err(RecordingConfigError::InvalidDataDir { path: path.clone() })
        );

        let dummy_secret = "not-a-real-secret-value";
        fs::write(
            &path,
            serde_json::json!({"encryption":{"enabled":true,"password":dummy_secret}}).to_string(),
        )
        .unwrap();
        let err = inspect_config().unwrap_err();
        assert_eq!(
            err,
            RecordingConfigError::PlaintextPasswordForbidden { path: path.clone() }
        );
        assert!(err.to_string().contains(&path.display().to_string()));
        assert!(!err.to_string().contains(dummy_secret));

        fs::remove_file(&path).unwrap();
        let outside = path.parent().unwrap().join("target.json");
        fs::write(&outside, "{}").unwrap();
        symlink(&outside, &path).unwrap();
        assert_eq!(
            inspect_config(),
            Err(RecordingConfigError::Symlink { path: path.clone() })
        );
    }

    #[test]
    fn set_encryption_enabled_preserves_other_fields_and_uses_0600() {
        let _sb = super::super::test_support::Sandbox::new("set-encryption");
        assert!(!inspect_config().unwrap().encrypted);

        // Missing file is initialized atomically with 0600 permissions.
        set_encryption_enabled(true).unwrap();
        let path = config_file();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(inspect_config().unwrap().encrypted);

        // Existing valid fields stay intact when toggling.
        fs::write(
            &path,
            r#"{"compression":{"enabled":false},"data_dir":"/tmp/custom","extra":42}"#,
        )
        .unwrap();
        set_encryption_enabled(true).unwrap();
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["encryption"]["enabled"], true);
        assert_eq!(value["compression"]["enabled"], false);
        assert_eq!(value["data_dir"], "/tmp/custom");
        assert_eq!(value["extra"], 42);

        // Legacy plaintext password refuses strict edits instead of overwriting silently.
        fs::write(
            &path,
            r#"{"encryption":{"enabled":true,"password":"dummy-legacy-value"}}"#,
        )
        .unwrap();
        assert!(matches!(
            set_encryption_enabled(false),
            Err(RecordingConfigError::PlaintextPasswordForbidden { .. })
        ));
    }

    #[test]
    fn legacy_password_inspect_read_and_strip_work_and_keep_0600() {
        let _sb = super::super::test_support::Sandbox::new("legacy-strip");
        make_private_dirs(&config_dir()).unwrap();
        let path = config_file();

        assert_eq!(
            inspect_legacy_password_kind().unwrap(),
            LegacyPasswordKind::None
        );
        assert!(matches!(
            read_legacy_password().unwrap(),
            LegacyPassword::None
        ));

        let dummy_legacy = "dummy-legacy-value";
        fs::write(
            &path,
            serde_json::json!({
                "compression": {"enabled": false},
                "encryption": {"enabled": true, "password": dummy_legacy}
            })
            .to_string(),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        assert_eq!(
            inspect_legacy_password_kind().unwrap(),
            LegacyPasswordKind::Secret
        );
        match read_legacy_password().unwrap() {
            LegacyPassword::Secret(secret) => assert_eq!(secret.as_str(), dummy_legacy),
            _ => panic!("expected LegacyPassword::Secret"),
        }

        strip_legacy_password(None).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(parsed["encryption"].get("password").is_none());
        assert_eq!(parsed["encryption"]["enabled"], true);
        assert_eq!(parsed["compression"]["enabled"], false);
        assert!(inspect_config().unwrap().encrypted);

        // Empty or non-string legacy values classify as InvalidValue and can still be stripped.
        for bad in [
            r#"{"encryption":{"enabled":true,"password":""}}"#,
            r#"{"encryption":{"enabled":true,"password":123}}"#,
            r#"{"encryption":{"enabled":true,"password":null}}"#,
        ] {
            fs::write(&path, bad).unwrap();
            assert_eq!(
                inspect_legacy_password_kind().unwrap(),
                LegacyPasswordKind::InvalidValue
            );
            assert!(matches!(
                read_legacy_password().unwrap(),
                LegacyPassword::InvalidValue
            ));
            strip_legacy_password(Some(false)).unwrap();
            assert!(!inspect_config().unwrap().encrypted);
        }
    }

    #[test]
    fn empty_relative_or_missing_xdg_and_home_never_recurse() {
        let sb = super::super::test_support::Sandbox::new("unset-xdg-home");
        let root = sb.dir.parent().unwrap();

        unsafe {
            std::env::remove_var("KORTERM_RECORDINGS_DATA_DIR");
            std::env::set_var("XDG_CONFIG_HOME", "");
            std::env::set_var("XDG_DATA_HOME", "");
        }
        assert_eq!(
            config_file(),
            root.join("home/.config/korterm/recordings/config.json")
        );
        assert_eq!(
            data_dir(),
            root.join("home/.local/share/korterm/recordings")
        );

        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", "relative/cfg");
            std::env::set_var("XDG_DATA_HOME", "relative/data");
        }
        assert_eq!(
            config_file(),
            root.join("home/.config/korterm/recordings/config.json")
        );
        assert_eq!(
            data_dir(),
            root.join("home/.local/share/korterm/recordings")
        );

        unsafe {
            std::env::remove_var("HOME");
            std::env::remove_var("XDG_CONFIG_HOME");
            std::env::remove_var("XDG_DATA_HOME");
        }
        assert_eq!(
            config_file(),
            PathBuf::from("./korterm/recordings/config.json")
        );
        assert!(!inspect_config().unwrap().encrypted);
        assert_eq!(data_dir(), PathBuf::from("./korterm/recordings"));
    }
}
