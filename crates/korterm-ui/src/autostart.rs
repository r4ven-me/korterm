//! XDG autostart desktop entry management.

use std::env;

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::settings::Settings;

const DESKTOP_FILE: &str = "me.r4ven.KorTerm.desktop";
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Synchronizes the XDG autostart entry with the saved settings.
pub(crate) fn sync(settings: &Settings) -> io::Result<()> {
    let directory = autostart_directory()?;
    if settings.autostart {
        let executable = running_executable()?;
        sync_at(&directory, &executable, true, settings.autostart_hidden)
    } else {
        sync_at(&directory, Path::new(""), false, false)
    }
}

/// Path of the running binary. When the file was replaced while KorTerm runs (for example by
/// `make install`), Linux reports the old inode as `<path> (deleted)`; the new file lives at
/// `<path>`, so the suffix is dropped. If nothing exists there, the entry would point nowhere.
fn running_executable() -> io::Result<PathBuf> {
    let path = env::current_exe()?;
    let Some(replaced) = path
        .to_str()
        .and_then(|text| text.strip_suffix(" (deleted)"))
    else {
        return Ok(path);
    };
    let replaced = PathBuf::from(replaced);
    if replaced.exists() {
        Ok(replaced)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            if crate::i18n::is_russian() {
                format!(
                    "исполняемого файла korterm больше нет по пути {}; запустите установленную копию и сохраните настройки снова",
                    replaced.display()
                )
            } else {
                format!(
                    "the korterm binary is no longer at {}; start the installed copy and save again",
                    replaced.display()
                )
            },
        ))
    }
}

fn autostart_directory() -> io::Result<PathBuf> {
    crate::settings::config_home()
        .map(|home| home.join("autostart"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                crate::i18n::text(
                    "neither XDG_CONFIG_HOME nor HOME is set",
                    "не заданы ни XDG_CONFIG_HOME, ни HOME",
                ),
            )
        })
}

/// Testable core which never consults the process environment.
fn sync_at(
    autostart_directory: &Path,
    executable: &Path,
    enabled: bool,
    hidden: bool,
) -> io::Result<()> {
    let destination = autostart_directory.join(DESKTOP_FILE);
    if !enabled {
        return match fs::remove_file(destination) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
    }

    if !executable.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::text(
                "autostart executable path must be absolute",
                "путь к исполняемому файлу автозапуска должен быть абсолютным",
            ),
        ));
    }
    let entry = desktop_entry(executable, hidden)?;
    fs::create_dir_all(autostart_directory)?;

    let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let temporary =
        autostart_directory.join(format!(".{DESKTOP_FILE}.tmp-{}-{id}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(entry.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn desktop_entry(executable: &Path, hidden: bool) -> io::Result<String> {
    let executable = executable.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::text(
                "autostart executable path is not valid UTF-8",
                "путь к исполняемому файлу автозапуска не является допустимым UTF-8",
            ),
        )
    })?;
    let hidden_argument = if hidden { " --hidden" } else { "" };
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=KorTerm\nComment=Terminal emulator with GPU rendering, profiles and themes\nIcon=me.r4ven.KorTerm\nExec={}{}\nTryExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        quote_exec_argument(executable),
        hidden_argument,
        escape_desktop_string(executable),
    ))
}

/// Quotes one argument after both desktop-entry string escaping and Exec parsing.
fn quote_exec_argument(argument: &str) -> String {
    let mut escaped = String::with_capacity(argument.len() + 2);
    escaped.push('"');
    for character in argument.chars() {
        match character {
            '\\' => escaped.push_str("\\\\\\\\"),
            '"' => escaped.push_str("\\\\\\\""),
            '$' => escaped.push_str("\\\\$"),
            '`' => escaped.push_str("\\\\`"),
            '%' => escaped.push_str("%%"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character => escaped.push(character),
        }
    }
    escaped.push('"');
    escaped
}

fn escape_desktop_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_directory(name: &str) -> PathBuf {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        env::temp_dir().join(format!(
            "korterm-autostart-{name}-{}-{id}",
            std::process::id()
        ))
    }

    #[test]
    fn exec_argument_escaping_handles_desktop_and_exec_syntax() {
        assert_eq!(
            quote_exec_argument(r#"/opt/Kor Term/k"o$r`t\erm%f"#),
            r#""/opt/Kor Term/k\\\"o\\$r\\`t\\\\erm%%f""#
        );
    }

    #[test]
    fn writes_entry_with_escaped_executable_and_hidden_argument() {
        let directory = temporary_directory("write");
        let executable = Path::new(r#"/opt/Kor Term/k"o$r`t\erm"#);

        sync_at(&directory, executable, true, true).unwrap();

        let entry = fs::read_to_string(directory.join(DESKTOP_FILE)).unwrap();
        assert!(entry.contains(&format!(
            "Exec={} --hidden\n",
            quote_exec_argument(executable.to_str().unwrap())
        )));
        assert!(entry.contains(&format!(
            "TryExec={}\n",
            escape_desktop_string(executable.to_str().unwrap())
        )));
        assert!(entry.contains("Terminal=false\n"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true\n"));
        // So Startup Applications dialogs (Cinnamon, GNOME Tweaks) show our icon and a
        // description instead of a generic gear and "No description".
        assert!(entry.contains("Icon=me.r4ven.KorTerm\n"));
        assert!(entry.contains("Comment="));
        assert_eq!(
            fs::read_dir(&directory).unwrap().count(),
            1,
            "the atomic temporary file must be renamed away"
        );

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn omits_hidden_argument_when_not_requested() {
        let directory = temporary_directory("visible");
        sync_at(&directory, Path::new("/usr/bin/korterm"), true, false).unwrap();

        let entry = fs::read_to_string(directory.join(DESKTOP_FILE)).unwrap();
        assert!(entry.contains("Exec=\"/usr/bin/korterm\"\n"));
        assert!(!entry.contains("--hidden"));

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn disabling_removes_only_our_entry_and_missing_is_ok() {
        let directory = temporary_directory("remove");
        fs::create_dir_all(&directory).unwrap();
        let other = directory.join("other.desktop");
        fs::write(&other, "other").unwrap();

        sync_at(&directory, Path::new(""), false, false).unwrap();
        fs::write(directory.join(DESKTOP_FILE), "ours").unwrap();
        sync_at(&directory, Path::new(""), false, false).unwrap();

        assert_eq!(fs::read_to_string(other).unwrap(), "other");
        assert!(!directory.join(DESKTOP_FILE).exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn enabled_entry_requires_an_absolute_executable() {
        let directory = temporary_directory("relative");
        let error = sync_at(&directory, Path::new("bin/korterm"), true, false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(!directory.exists());
    }
}
