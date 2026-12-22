//! Tab names from a template. `{title}` is the title the shell reports, `{cwd}` the directory the
//! shell is in (with `~` for the home directory), `{cwd-name}` its last component, and `{user}`
//! and `{host}` the account and machine names. Other text is copied as it is.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// The template used until the user sets `tab-title`: the shell's own title.
pub const DEFAULT: &str = "{title}";

/// The local account name, from `$USER`, or `$LOGNAME` if that is unset.
pub(crate) fn local_user() -> String {
    env::var("USER")
        .or_else(|_| env::var("LOGNAME"))
        .unwrap_or_default()
}

/// The local machine name, read from the kernel.
fn local_host() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .unwrap_or_default()
}

/// `user@host` for this machine. Used as a tab's title before its shell has reported one of its
/// own, so a new tab never shows the application's own name.
pub fn local_identity() -> String {
    match (local_user(), local_host()) {
        (user, host) if !user.is_empty() && !host.is_empty() => format!("{user}@{host}"),
        (user, _) if !user.is_empty() => user,
        (_, host) if !host.is_empty() => host,
        _ => "KorTerm".to_string(),
    }
}

const PLACEHOLDERS: [&str; 5] = ["title", "cwd", "cwd-name", "user", "host"];

enum Piece<'a> {
    Text(&'a str),
    Field(&'a str),
}

fn pieces(template: &str) -> Result<Vec<Piece<'_>>, String> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        let (text, from) = rest.split_at(at);
        if !text.is_empty() {
            out.push(Piece::Text(text));
        }
        if from.starts_with('}') {
            return Err(crate::i18n::text(
                "a } without a matching {",
                "символ } без соответствующего {",
            )
            .to_string());
        }
        let Some(end) = from.find('}') else {
            return Err(crate::i18n::text(
                "a { without a matching }",
                "символ { без соответствующего }",
            )
            .to_string());
        };
        let name = &from[1..end];
        if !PLACEHOLDERS.contains(&name) {
            return Err(if crate::i18n::is_russian() {
                format!("неизвестный заполнитель {{{name}}}")
            } else {
                format!("unknown placeholder {{{name}}}")
            });
        }
        out.push(Piece::Field(name));
        rest = &from[end + 1..];
    }
    if !rest.is_empty() {
        out.push(Piece::Text(rest));
    }
    Ok(out)
}

/// Checks a template before it is saved: braces must pair up and every placeholder must exist.
pub fn check(template: &str) -> Result<(), String> {
    pieces(template).map(|_| ())
}

/// The values a template is expanded with, read once when the settings are applied.
#[derive(Debug, Clone, PartialEq)]
pub struct Names {
    template: String,
    user: String,
    host: String,
    home: Option<PathBuf>,
}

impl Names {
    /// An empty template is the default one, which shows the shell's title.
    pub fn new(template: &str) -> Self {
        let template = if template.trim().is_empty() {
            DEFAULT
        } else {
            template
        };
        Self {
            template: template.to_string(),
            user: local_user(),
            host: local_host(),
            home: env::var_os("HOME").map(PathBuf::from),
        }
    }

    /// Whether the template shows the directory, so the directory must be polled.
    pub fn uses_cwd(&self) -> bool {
        pieces(&self.template).is_ok_and(|pieces| {
            pieces
                .iter()
                .any(|piece| matches!(piece, Piece::Field("cwd" | "cwd-name")))
        })
    }

    /// The name for a tab whose shell reports `title` and is in `cwd`. A template that fails
    /// to parse shows the shell's title, so a bad setting never leaves a tab unnamed.
    pub fn expand(&self, title: &str, cwd: Option<&Path>) -> String {
        let Ok(pieces) = pieces(&self.template) else {
            return title.to_string();
        };
        let mut out = String::new();
        for piece in pieces {
            match piece {
                Piece::Text(text) => out.push_str(text),
                Piece::Field("title") => out.push_str(title),
                Piece::Field("cwd") => {
                    if let Some(cwd) = cwd {
                        out.push_str(&self.abbreviate_home(cwd));
                    }
                }
                Piece::Field("cwd-name") => {
                    if let Some(cwd) = cwd {
                        // The root has no name of its own; it shows as a slash.
                        let name = cwd.file_name().map_or_else(
                            || "/".to_string(),
                            |name| name.to_string_lossy().into_owned(),
                        );
                        out.push_str(&name);
                    }
                }
                Piece::Field("user") => out.push_str(&self.user),
                Piece::Field("host") => out.push_str(&self.host),
                Piece::Field(_) => {}
            }
        }
        out
    }

    /// The window follows the active local directory, independently of tab-name templates.
    pub(crate) fn window_title(&self, cwd: Option<&Path>, fallback: &str) -> String {
        cwd.map_or_else(|| fallback.to_string(), |cwd| self.abbreviate_home(cwd))
    }

    fn abbreviate_home(&self, cwd: &Path) -> String {
        if let Some(home) = &self.home {
            if let Ok(rest) = cwd.strip_prefix(home) {
                return if rest.as_os_str().is_empty() {
                    "~".to_string()
                } else {
                    format!("~/{}", rest.display())
                };
            }
        }
        cwd.display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(template: &str) -> Names {
        Names {
            template: template.to_string(),
            user: "ivan".to_string(),
            host: "box".to_string(),
            home: Some(PathBuf::from("/home/ivan")),
        }
    }

    #[test]
    fn local_identity_is_user_at_host_on_a_real_machine() {
        let id = local_identity();
        assert!(!id.is_empty());
        assert_ne!(id, "KorTerm");
    }

    #[test]
    fn the_default_template_is_the_shell_title() {
        assert_eq!(names(DEFAULT).expand("vim", None), "vim");
        assert!(!names(DEFAULT).uses_cwd());
        assert_eq!(Names::new("").expand("vim", None), "vim");
        assert_eq!(Names::new("  ").expand("vim", None), "vim");
    }

    #[test]
    fn placeholders_expand_and_other_text_is_kept() {
        let n = names("{user}@{host}: {cwd-name}");
        assert_eq!(n.expand("", Some(Path::new("/srv/app"))), "ivan@box: app");
        assert!(n.uses_cwd());
    }

    #[test]
    fn cwd_inside_home_is_abbreviated_with_a_tilde() {
        let n = names("{cwd}");
        assert_eq!(n.expand("", Some(Path::new("/home/ivan/src"))), "~/src");
        assert_eq!(n.expand("", Some(Path::new("/home/ivan"))), "~");
        assert_eq!(
            n.expand("", Some(Path::new("/home/ivanov"))),
            "/home/ivanov"
        );
    }

    #[test]
    fn window_title_uses_directory_independently_of_the_tab_template() {
        let n = names("{user}@{host}: {title}");
        assert_eq!(n.window_title(Some(Path::new("/home/ivan")), "shell"), "~");
        assert_eq!(
            n.window_title(Some(Path::new("/home/ivan/src")), "shell"),
            "~/src"
        );
        assert_eq!(
            n.window_title(Some(Path::new("/home/ivanov")), "shell"),
            "/home/ivanov"
        );
        assert_eq!(n.window_title(Some(Path::new("/")), "shell"), "/");
        assert_eq!(n.window_title(None, "Playback: host"), "Playback: host");
        assert_eq!(
            n.expand("shell", Some(Path::new("/tmp"))),
            "ivan@box: shell"
        );
    }

    #[test]
    fn root_has_a_slash_as_its_name() {
        assert_eq!(names("{cwd-name}").expand("", Some(Path::new("/"))), "/");
    }

    #[test]
    fn a_missing_directory_expands_to_nothing() {
        assert_eq!(names("[{cwd}]").expand("t", None), "[]");
    }

    #[test]
    fn bad_templates_are_refused_and_fall_back_to_the_title() {
        assert!(check("{nope}").is_err());
        assert!(check("{title").is_err());
        assert!(check("title}").is_err());
        assert!(check("{title} {cwd}").is_ok());
        assert_eq!(names("{nope}").expand("vim", None), "vim");
    }
}
