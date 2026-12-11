//! KorTerm's private recording storage and encryption/compression configuration.
//! The archive format is compatible with korecord, but paths and settings are independent.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("korterm").join("recordings")
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

pub(crate) fn checked_config() -> io::Result<serde_json::Value> {
    load_config_at(&config_file())
}

fn load_config_at(path: &Path) -> io::Result<serde_json::Value> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            return Ok(serde_json::json!({}))
        }
        Err(e) => return Err(e),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid recording configuration",
        )
    };
    if !value.is_object() {
        return Err(invalid());
    }
    for section in ["encryption", "compression"] {
        if let Some(settings) = value.get(section) {
            if !settings.is_object() {
                return Err(invalid());
            }
            if settings.get("enabled").is_some_and(|v| !v.is_boolean()) {
                return Err(invalid());
            }
        }
    }
    if value.get("data_dir").is_some_and(|v| !v.is_string())
        || value
            .get("encryption")
            .and_then(|v| v.get("password"))
            .is_some()
    {
        return Err(invalid());
    }
    Ok(value)
}

fn load_config() -> serde_json::Value {
    checked_config().unwrap_or_else(|_| serde_json::json!({"encryption": {"enabled": true}}))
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
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("korterm").join("recordings")
}

pub fn db_path() -> PathBuf {
    data_dir().join("index.db")
}

/// A password to try from `$KORTERM_RECORDINGS_PASSWORD`.
/// Recording fails closed when encryption is enabled without an available password.
pub fn resolve_password() -> Option<zeroize::Zeroizing<String>> {
    resolve_password_from(&checked_config().ok()?)
}

pub(crate) fn resolve_password_from(
    _settings: &serde_json::Value,
) -> Option<zeroize::Zeroizing<String>> {
    if let Ok(env) = std::env::var("KORTERM_RECORDINGS_PASSWORD") {
        if !env.is_empty() {
            return Some(zeroize::Zeroizing::new(env));
        }
    }
    None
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
}
