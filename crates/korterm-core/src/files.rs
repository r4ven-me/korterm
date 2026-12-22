//! Writing the application's own files (host groups, saved passwords, quick commands).

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Writes `text` to `path` through a temporary file that is synced and then renamed over it, so a
/// crash cannot leave a half-written file. The file is private to the user (0600) in a 0700
/// directory, and a `path` that is a symlink stays one: its target is replaced.
pub fn write_private(path: &Path, text: &str) -> io::Result<()> {
    write_private_bytes(path, text.as_bytes())
}

/// Binary counterpart of [`write_private`], used by compressed private state.
pub fn write_private_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(dir) = target.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let tmp = target.with_extension(format!("yaml.{}.tmp", std::process::id()));
    // A leftover from a crashed run; `create_new` below refuses to follow anything else.
    let _ = fs::remove_file(&tmp);
    let written = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, &target)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Writes `text` to `path` only when `path` does not exist yet (not even as a broken symlink).
/// Returns `Ok(true)` if created, or `Ok(false)` if `path` already existed.
pub fn write_private_if_missing(path: &Path, text: &str) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    let write_tmp = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })();
    if let Err(err) = write_tmp {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    let link_result = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match link_result {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e)
            if e.kind() == io::ErrorKind::Unsupported
                || (e.kind() == io::ErrorKind::PermissionDenied
                    && matches!(fs::symlink_metadata(path), Err(meta) if meta.kind() == io::ErrorKind::NotFound)) =>
        {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(mut file) => {
                    let result = (|| -> io::Result<()> {
                        file.write_all(text.as_bytes())?;
                        file.sync_all()
                    })();
                    if result.is_err() {
                        let _ = fs::remove_file(path);
                    }
                    result.map(|()| true)
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(false),
                Err(err) => Err(err),
            }
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn write_private_if_missing_creates_private_files_and_preserves_existing() {
        let root = std::env::temp_dir().join(format!(
            "korterm-core-files-test-{}-{}",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("nested");
        let path = dir.join("quick-commands.yaml");

        assert!(write_private_if_missing(&path, "first").unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "first");
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!write_private_if_missing(&path, "second").unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "first");

        let _ = fs::remove_dir_all(&root);
    }
}
