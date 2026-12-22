//! A session's on-disk artifact: one tar container per session (the `.rec` extension). korecord
//! keeps a `"cast"` member (the asciicast recording) and, once built, a `"txt"` one (the
//! searchable transcript); korterm writes `"cast"` the same way, but does not build `"txt"` —
//! its own recordings browser reads `"cast"` directly instead. Matches korecord's own
//! `archive.py` for what it does write: the tar itself is never compressed (a member's own
//! bytes are already packed by [`super::compress`]), so a reader of either program finds the
//! same member names holding the same bytes.

use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use tar::{Archive, Builder, Header};

use super::config;

/// Every member of `path`, by name, in no particular order.
fn read_all_members(path: &Path) -> io::Result<Vec<(String, Vec<u8>)>> {
    let boundary = super::boundary::Parent::open(path)?;
    let bytes = super::boundary::read(&boundary.path(), super::MAX_INPUT)?;
    let file = std::io::Cursor::new(bytes);
    let mut archive = Archive::new(file);
    let mut members = Vec::new();
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.to_string_lossy().into_owned();
        let mut data = Vec::new();
        total = total.saturating_add(entry.size());
        if !entry.header().entry_type().is_file() || total > super::MAX_INPUT {
            return Err(io::Error::other("invalid or oversized archive member"));
        }
        entry
            .by_ref()
            .take(super::MAX_INPUT + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > super::MAX_INPUT {
            return Err(io::Error::other("archive member exceeds limit"));
        }
        if members.len() >= 128 {
            return Err(io::Error::other("too many archive members"));
        }
        members.push((name, data));
    }
    Ok(members)
}

/// Writes `members` to `path` from scratch, aside and then moved into place, so `path` ends up
/// either absent, the old archive, or the complete new one — never half written. A caller that
/// takes an existing archive as proof a recording was packed (as `repair` does) depends on this.
fn write_members(path: &Path, members: &[(&str, &[u8])]) -> io::Result<()> {
    let total = members
        .iter()
        .try_fold(1024u64, |total, (_, data)| {
            total.checked_add(512 + (data.len() as u64).div_ceil(512) * 512)
        })
        .ok_or_else(|| io::Error::other("archive size overflow"))?;
    if total > super::MAX_INPUT {
        return Err(io::Error::other("archive exceeds size limit"));
    }
    config::make_private_dirs(path.parent().unwrap_or(Path::new(".")))?;
    let boundary = super::boundary::Parent::open(path)?;
    let anchored = boundary.path();
    let path = anchored.as_path();
    let temp = path.with_file_name(format!(
        "{}.tmp.{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let result = (|| -> io::Result<()> {
        let file = config::create_private(&temp)?;
        {
            let mut builder = Builder::new(io::BufWriter::new(&file));
            for (name, data) in members {
                let mut header = Header::new_gnu();
                header.set_path(name)?;
                header.set_size(data.len() as u64);
                header.set_mode(0o600);
                header.set_cksum();
                builder.append(&header, *data)?;
            }
            builder.into_inner()?.flush()?;
        }
        file.sync_all()?;
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Creates `path` from scratch with one member — overwrites anything already there.
pub fn create(path: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    write_members(path, &[(name, data)])
}

/// `None` if `path` has no member called `name` — e.g. korterm's own recordings never have a
/// `"txt"` member (see the module doc).
pub fn read_member(path: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    for (member, data) in read_all_members(path)? {
        if member == name {
            return Ok(Some(data));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "korterm-record-archive-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn excessive_member_count_is_rejected_even_when_cast_is_first() {
        let path = scratch("member-count").join("many.rec");
        let members: Vec<(&str, &[u8])> = (0..129).map(|_| ("cast", b"x".as_slice())).collect();
        write_members(&path, &members).unwrap();
        assert!(read_member(&path, "cast").is_err());
    }

    #[test]
    fn oversized_archive_and_declared_member_are_rejected() {
        let dir = scratch("limits");
        let path = dir.join("large.rec");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(super::super::MAX_INPUT + 1)
            .unwrap();
        assert!(read_member(&path, "cast").is_err());
        let file = std::fs::File::create(&path).unwrap();
        let mut header = Header::new_gnu();
        header.set_path("cast").unwrap();
        header.set_size(super::super::MAX_INPUT + 1);
        header.set_mode(0o600);
        header.set_cksum();
        use std::io::Write;
        (&file).write_all(header.as_bytes()).unwrap();
        assert!(read_member(&path, "cast").is_err());
    }

    #[test]
    fn symlink_parent_leaf_and_temp_cannot_escape() {
        use std::os::unix::fs::symlink;
        let dir = scratch("symlinks");
        let outside = scratch("outside");
        let victim = outside.join("victim");
        fs::write(&victim, b"keep").unwrap();
        symlink(&outside, dir.join("link")).unwrap();
        assert!(create(&dir.join("link/victim"), "cast", b"bad").is_err());
        symlink(&victim, dir.join("leaf.rec")).unwrap();
        assert!(read_member(&dir.join("leaf.rec"), "cast").is_err());
        assert!(create(&dir.join("leaf.rec"), "cast", b"bad").is_err());
        symlink(
            &victim,
            dir.join(format!("safe.rec.tmp.{}", std::process::id())),
        )
        .unwrap();
        assert!(create(&dir.join("safe.rec"), "cast", b"bad").is_err());
        assert_eq!(fs::read(victim).unwrap(), b"keep");
    }

    #[test]
    fn create_writes_a_member_a_reader_finds_by_name() {
        let path = scratch("basic").join("s.rec");
        create(&path, "cast", b"the recording").unwrap();
        assert_eq!(
            read_member(&path, "cast").unwrap(),
            Some(b"the recording".to_vec())
        );
        assert_eq!(read_member(&path, "txt").unwrap(), None);
    }

    #[test]
    fn create_makes_the_parent_directory_and_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("perm");
        let path = dir.join("nested").join("s.rec");
        create(&path, "cast", b"x").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    #[test]
    fn creating_the_same_path_twice_replaces_it() {
        let path = scratch("replace").join("s.rec");
        create(&path, "cast", b"a").unwrap();
        create(&path, "cast", b"b").unwrap();
        assert_eq!(read_member(&path, "cast").unwrap(), Some(b"b".to_vec()));
    }

    /// The real cross-check: a `.rec` korterm writes must open with whatever tar reader korec
    /// (Python's own `tarfile`) uses — and the other way around.
    #[test]
    fn python_tarfile_reads_what_korterm_writes_and_the_other_way_around() {
        let dir = scratch("cross");
        let rust_path = dir.join("rust.rec");
        create(&rust_path, "cast", b"hello from rust\xe2\x9c\x93").unwrap();

        let python_path = dir.join("python.rec");
        let script = format!(
            "import tarfile, io, sys\n\
             with tarfile.open({rust:?}, 'r') as tar:\n\
             \x20   cast = tar.extractfile('cast').read()\n\
             assert cast == b'hello from rust\\xe2\\x9c\\x93', cast\n\
             with tarfile.open({python:?}, 'w') as tar:\n\
             \x20   data = b'hello from python'\n\
             \x20   info = tarfile.TarInfo(name='cast')\n\
             \x20   info.size = len(data)\n\
             \x20   tar.addfile(info, io.BytesIO(data))\n\
             print('ok')\n",
            rust = rust_path.to_string_lossy(),
            python = python_path.to_string_lossy(),
        );
        let output = std::process::Command::new("python3")
            .arg("-I")
            .arg("-c")
            .arg(&script)
            .output()
            .expect("run python3");
        assert!(
            output.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        assert_eq!(
            read_member(&python_path, "cast").unwrap(),
            Some(b"hello from python".to_vec())
        );
    }
}
