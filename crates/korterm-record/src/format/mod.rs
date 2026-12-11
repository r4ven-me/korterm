//! The on-disk format a recording ends up in, byte-for-byte compatible with
//! [korecord](https://git.r4ven.me/ivan/korecord)'s own: the same `.rec` tar archive, the
//! same zstd+AES-GCM packing and SQLite schema, with separate storage and configuration.
//! korterm writes and reads this format itself; it no longer spawns `korec` to do it, but a
//! recording made by either program stays readable by the other, and by `korec`'s own CLI
//! when explicitly opened with compatible tools. Neither program shares its default index.

pub(crate) mod boundary;
pub(crate) const MAX_INPUT: u64 = 64 << 20;
pub mod archive;
pub mod compress;
pub mod config;
pub mod crypto;
pub mod index;
pub mod session;

/// Whether a pid korecord's index recorded is still a running process — `true` for a process
/// that exists whether or not it is ours to signal, so a session recorded as a different user
/// (shared data dir) is not wrongly treated as dead.
pub(crate) fn pid_alive(pid: i64) -> bool {
    let Ok(pid) = u32::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks whether the process exists; it sends nothing and has no
    // other effect.
    let killed = unsafe { libc::kill(pid as libc::pid_t, 0) };
    killed == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Recording and XDG environment variables are process-wide. Sandbox tests hold this lock
/// and isolate both application namespaces, so they never access real recordings or passwords.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;
    use std::sync::MutexGuard;

    pub(crate) struct Sandbox {
        _guard: MutexGuard<'static, ()>,
        pub dir: PathBuf,
        saved_env: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl Sandbox {
        pub fn new(tag: &str) -> Self {
            let guard = super::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir =
                std::env::temp_dir().join(format!("korterm-record-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("data")).unwrap();
            std::fs::create_dir_all(dir.join("config")).unwrap();
            let saved_env = [
                "HOME",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "KORTERM_RECORDINGS_DATA_DIR",
                "KORTERM_RECORDINGS_PASSWORD",
                "KORECORD_DATA_DIR",
                "KORECORD_PASSWORD",
            ]
            .into_iter()
            .map(|name| (name, std::env::var_os(name)))
            .collect();
            // SAFETY: held exclusively by `_guard` for as long as `Self` lives.
            unsafe {
                std::env::set_var("HOME", dir.join("home"));
                std::env::set_var("KORTERM_RECORDINGS_DATA_DIR", dir.join("data"));
                std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
                std::env::set_var("XDG_DATA_HOME", dir.join("xdg-data"));
                std::env::remove_var("KORTERM_RECORDINGS_PASSWORD");
                std::env::remove_var("KORECORD_DATA_DIR");
                std::env::remove_var("KORECORD_PASSWORD");
            }
            Self {
                _guard: guard,
                dir: dir.join("data"),
                saved_env,
            }
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            // SAFETY: still held exclusively by `self._guard` until this returns.
            unsafe {
                for (name, value) in &self.saved_env {
                    match value {
                        Some(value) => std::env::set_var(name, value),
                        None => std::env::remove_var(name),
                    }
                }
            }
            let _ = std::fs::remove_dir_all(self.dir.parent().unwrap_or(&self.dir));
        }
    }
}
