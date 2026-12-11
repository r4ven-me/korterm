//! Linux descriptor-anchored paths: never follow a symlink in a storage path.
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

pub(crate) struct Parent {
    directory: File,
    name: std::ffi::OsString,
}
impl Parent {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()?.join(path)
        };
        let name = absolute
            .file_name()
            .ok_or_else(|| io::Error::other("missing filename"))?
            .to_owned();
        let directory = directory(absolute.parent().unwrap(), false)?;
        let result = Self { directory, name };
        if std::fs::symlink_metadata(result.path()).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(io::Error::other("symlink in recording path"));
        }
        Ok(result)
    }
    pub(crate) fn path(&self) -> PathBuf {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!("/proc/self/fd/{}", self.directory.as_raw_fd())).join(&self.name)
    }
}

/// The resolved form of the longest existing ancestor of the data directory that `path` lies
/// under, and how many components of `path` it covers.
fn trusted_prefix(path: &Path) -> Option<(PathBuf, usize)> {
    let base = super::config::data_dir();
    if !base.is_absolute() || !path.starts_with(&base) {
        return None;
    }
    let mut ancestor = base.as_path();
    loop {
        if let Ok(resolved) = ancestor.canonicalize() {
            return Some((resolved, ancestor.components().count()));
        }
        ancestor = ancestor.parent()?;
    }
}

pub(crate) fn directory(path: &Path, create: bool) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut components = absolute.components().collect::<Vec<_>>();
    let mut dir = if absolute.starts_with("/proc/self/fd") && components.len() >= 5 {
        let fd_path: PathBuf = components.drain(..5).collect();
        File::open(fd_path)?
    } else if let Some((trusted, used)) = trusted_prefix(&absolute) {
        // The user's own path to the data directory may use symlinks (`~/.local/share` kept
        // elsewhere, `/home` on `/var/home`); only what is below it is checked.
        components.drain(..used);
        File::open(trusted)?
    } else {
        File::open("/")?
    };
    for part in components {
        let name = match part {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(n) => n,
            _ => return Err(io::Error::other("invalid storage path")),
        };
        let child = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(name);
        if create {
            use std::os::unix::fs::DirBuilderExt;
            match std::fs::DirBuilder::new().mode(0o700).create(&child) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(child)?;
    }
    Ok(dir)
}

pub(crate) fn read(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > max {
        return Err(io::Error::other(
            "recording input exceeds limit or is not a regular file",
        ));
    }
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data)?;
    if data.len() as u64 > max {
        return Err(io::Error::other("recording input exceeds limit"));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::super::test_support::Sandbox;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_symlink_above_the_data_dir_is_followed_but_one_below_it_is_not() {
        let sandbox = Sandbox::new("boundary-symlink");
        let real = sandbox.dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = sandbox.dir.join("link");
        symlink(&real, &link).unwrap();
        let data = link.join("recordings");
        std::env::set_var("KORTERM_RECORDINGS_DATA_DIR", &data);
        super::super::config::make_private_dirs(&data.join("host")).unwrap();
        assert!(real.join("recordings/host").is_dir());
        symlink(&real, data.join("escape")).unwrap();
        assert!(super::directory(&data.join("escape").join("x"), true).is_err());
    }
}
