//! The passwords of SSH hosts in the system keyring. `hosts.yaml`
//! remembers where each one is kept, so that connecting to a host that has none does not go to
//! the keyring (which may ask to be unlocked) at all.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use korterm_ssh::meta::{IdentityPassphrase, PasswordWhere};
use korterm_ssh::store::{self, Paths};
use zeroize::Zeroizing;

use crate::keyring;

/// Whether a keyring can be used, and if not, whether there is none or it did not answer.
pub enum Availability {
    Yes,
    /// No Secret Service, or no default keyring.
    No(String),
    /// There is one, but it could not be used (unlocking was refused, or it timed out): that is
    /// no reason to offer plain text, and nothing is saved.
    Failed(String),
}

pub async fn keyring_availability() -> Availability {
    match keyring::available().await {
        Ok(()) => Availability::Yes,
        Err(err) if err.is_unavailable() => Availability::No(err.to_string()),
        Err(err) => Availability::Failed(err.to_string()),
    }
}

/// The password kept for `host` in the place `kept` says.
pub async fn lookup(
    _paths: &Paths,
    host: &str,
    kept: PasswordWhere,
) -> Result<Option<Zeroizing<String>>, String> {
    match kept {
        PasswordWhere::Keyring => keyring::lookup(host).await.map_err(|e| e.to_string()),
    }
}

/// What `save` did.
pub struct Saved {
    pub kept: PasswordWhere,
    /// Something that did not go as it should, though the password is saved.
    pub warning: Option<String>,
}

/// Keeps `secret` for `host` in the keyring. Records where in `hosts.yaml`; when that fails the password is taken out
/// again, so that no item is left that nothing points to.
pub async fn save(paths: &Paths, host: &str, secret: &str) -> Result<Saved, String> {
    let kept = match keyring::store(host, secret).await {
        Ok(()) => PasswordWhere::Keyring,
        Err(err) => return Err(err.to_string()),
    };
    let recorded = store::update_meta(paths, |meta| {
        meta.set_password(host, Some(kept));
        Ok(())
    });
    if let Err(err) = recorded {
        let rollback = match kept {
            PasswordWhere::Keyring => keyring::remove(host)
                .await
                .map_err(|rollback| rollback.to_string()),
        };
        return match rollback {
            Ok(()) => Err(err.to_string()),
            Err(rollback) => Err(if crate::i18n::is_russian() {
                format!("{err}; удалить сохранённый пароль также не удалось: {rollback}")
            } else {
                format!("{err}; removing the saved password also failed: {rollback}")
            }),
        };
    }
    Ok(Saved {
        kept,
        warning: None,
    })
}

pub async fn forget(paths: &Paths, host: &str, kept: Option<PasswordWhere>) -> Result<(), String> {
    let previous = match kept {
        Some(where_kept) => lookup(paths, host, where_kept).await?,
        None => None,
    };
    if kept == Some(PasswordWhere::Keyring) {
        keyring::remove(host).await.map_err(|err| err.to_string())?;
    }
    if let Err(err) = store::update_meta(paths, |meta| {
        meta.set_password(host, None);
        Ok(())
    }) {
        let rollback = match (kept, previous.as_ref()) {
            (Some(PasswordWhere::Keyring), Some(secret)) => keyring::store(host, secret)
                .await
                .map_err(|rollback| rollback.to_string()),
            _ => Ok(()),
        };
        return match rollback {
            Ok(()) => Err(err.to_string()),
            Err(rollback) => Err(if crate::i18n::is_russian() {
                format!("{err}; восстановить удалённый пароль также не удалось: {rollback}")
            } else {
                format!("{err}; restoring the deleted password also failed: {rollback}")
            }),
        };
    }
    Ok(())
}

/// Moves the password of a renamed host to its new name. The old one is forgotten only once the
/// new one is saved.
pub async fn rename(
    paths: &Paths,
    old: &str,
    new: &str,
    kept: PasswordWhere,
) -> Result<PasswordWhere, String> {
    let Some(secret) = lookup(paths, old, kept).await? else {
        // Nothing is kept after all: the flag was stale, and does not follow.
        forget(paths, old, Some(kept)).await?;
        return Ok(kept);
    };
    let saved = save(paths, new, &secret).await?;
    forget(paths, old, Some(kept)).await?;
    Ok(saved.kept)
}

/// How long after a tab opens its saved password may still be typed. A prompt that comes later
/// is not the login's.
const PROMPT_WINDOW: Duration = Duration::from_secs(30);

/// A saved password waiting in a tab for ssh to ask for it. It is typed at most once: into the
/// pane the tab was opened with, while ssh is in the foreground and the terminal is set the way a
/// password prompt sets it (echo off, a line at a time), and only for a prompt that is for this
/// host: ssh names the account and host it asks for, so the password of a host is never typed at
/// the prompt of a jump host. The tab drops it (wiping it) when it is used or too old.
pub struct PendingPassword {
    secret: Zeroizing<String>,
    pane: usize,
    deadline: Instant,
    /// The account and host the prompt must name.
    user: String,
    host: String,
    /// Whether the connection goes through other hosts (`ProxyJump`): then a prompt that names
    /// nobody could be a jump host's, and is not answered.
    through_jump: bool,
}

impl PendingPassword {
    pub fn new(
        secret: Zeroizing<String>,
        pane: usize,
        user: &str,
        host: &str,
        through_jump: bool,
    ) -> Self {
        Self::with_deadline(
            secret,
            pane,
            user,
            host,
            through_jump,
            Instant::now() + PROMPT_WINDOW,
        )
    }

    fn with_deadline(
        secret: Zeroizing<String>,
        pane: usize,
        user: &str,
        host: &str,
        through_jump: bool,
        deadline: Instant,
    ) -> Self {
        Self {
            secret,
            pane,
            deadline,
            user: user.to_string(),
            host: host.to_string(),
            through_jump,
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        now > self.deadline
    }

    /// Whether the password should be typed now, as far as the text goes: `pane` is the one it
    /// was saved for, and `line` (the text at its cursor) is a prompt for a password that is for
    /// this account and host. (The state of the terminal is checked by the caller.)
    pub fn fits(&self, pane: usize, line: &str) -> bool {
        pane == self.pane
            && match classify(line) {
                Prompt::Named { user, host } => {
                    user.eq_ignore_ascii_case(&self.user)
                        && (host.is_empty() || same_host(host, &self.host))
                }
                Prompt::Bare => !self.through_jump,
                Prompt::Other => false,
            }
    }

    /// What to type: the password and the Enter that sends it.
    pub fn keystrokes(&self) -> Zeroizing<Vec<u8>> {
        let mut bytes = Zeroizing::new(self.secret.as_bytes().to_vec());
        bytes.push(b'\r');
        bytes
    }
}

/// A key passphrase binding waiting for one exact OpenSSH prompt. Unlike `PendingPassword`, this
/// contains no secret: Secret Service is queried lazily only after all prompt checks pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingIdentityPassphrase {
    host: String,
    identity_file: PathBuf,
    pane: usize,
    deadline: Instant,
}

impl PendingIdentityPassphrase {
    pub fn new(host: &str, identity_file: PathBuf, pane: usize) -> Self {
        Self {
            host: host.to_string(),
            identity_file,
            pane,
            deadline: Instant::now() + PROMPT_WINDOW,
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        now > self.deadline
    }

    pub fn fits(&self, pane: usize, line: &str) -> bool {
        pane == self.pane
            && identity_passphrase_prompt(line).is_some_and(|path| path == self.identity_file)
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn identity_file(&self) -> &Path {
        &self.identity_file
    }
}

/// Lexically normalizes an absolute identity path without resolving symlinks or requiring the
/// key to exist. A path with `..` is refused. This is the exact representation stored in metadata and keyring attributes.
pub fn normalize_identity_path(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::CurDir => {}
            // Symlinks are not resolved, so `..` could name another key than the file ssh reads.
            Component::ParentDir => return None,
            Component::Normal(part) => normalized.push(part),
            Component::Prefix(_) => return None,
        }
    }
    normalized.to_str()?;
    Some(normalized)
}

/// Accepts only the exact English OpenSSH key prompt and returns its normalized absolute path.
pub fn identity_passphrase_prompt(line: &str) -> Option<PathBuf> {
    let line = line.trim_end();
    if line.len() > 4096 || line.chars().any(char::is_control) {
        return None;
    }
    let path = line
        .strip_prefix("Enter passphrase for key '")?
        .strip_suffix("':")?;
    if path.is_empty() || path.contains('\'') {
        return None;
    }
    normalize_identity_path(Path::new(path))
}

pub async fn lookup_identity_passphrase(
    host: &str,
    binding: &IdentityPassphrase,
) -> Result<Option<Zeroizing<String>>, String> {
    keyring::lookup_identity_passphrase(host, &binding.identity_file)
        .await
        .map_err(|err| err.to_string())
}

pub async fn store_identity_secret(
    host: &str,
    identity_file: &Path,
    secret: &str,
) -> Result<(), String> {
    keyring::store_identity_passphrase(host, identity_file, secret)
        .await
        .map_err(|err| err.to_string())
}

pub async fn remove_identity_secret(host: &str, identity_file: &Path) -> Result<(), String> {
    keyring::remove_identity_passphrase(host, identity_file)
        .await
        .map_err(|err| err.to_string())
}

pub async fn restore_identity_passphrase(
    paths: &Paths,
    host: &str,
    binding: &IdentityPassphrase,
    secret: &str,
) -> Result<(), String> {
    store_identity_secret(host, &binding.identity_file, secret).await?;
    if let Err(err) = store::update_meta(paths, |meta| {
        meta.set_identity_passphrase(host, Some(binding.clone()));
        Ok(())
    }) {
        return match remove_identity_secret(host, &binding.identity_file).await {
            Ok(()) => Err(err.to_string()),
            Err(rollback) => Err(if crate::i18n::is_russian() {
                format!(
                    "{err}; удалить восстановленную запись из хранилища ключей также не удалось: {rollback}"
                )
            } else {
                format!("{err}; removing the restored keyring item also failed: {rollback}")
            }),
        };
    }
    Ok(())
}

pub async fn forget_identity_passphrase(
    paths: &Paths,
    host: &str,
    binding: Option<&IdentityPassphrase>,
) -> Result<(), String> {
    let previous = match binding {
        Some(binding) => lookup_identity_passphrase(host, binding).await?,
        None => None,
    };
    if let Some(binding) = binding {
        remove_identity_secret(host, &binding.identity_file).await?;
    }
    if let Err(err) = store::update_meta(paths, |meta| {
        meta.set_identity_passphrase(host, None);
        Ok(())
    }) {
        let rollback = match (binding, previous.as_ref()) {
            (Some(binding), Some(secret)) => {
                store_identity_secret(host, &binding.identity_file, secret).await
            }
            _ => Ok(()),
        };
        return match rollback {
            Ok(()) => Err(err.to_string()),
            Err(rollback) => Err(if crate::i18n::is_russian() {
                format!("{err}; восстановить удалённую ключевую фразу также не удалось: {rollback}")
            } else {
                format!("{err}; restoring the deleted key passphrase also failed: {rollback}")
            }),
        };
    }
    Ok(())
}

/// What a prompt line asks for, and of whom.
#[derive(Debug, PartialEq, Eq)]
enum Prompt<'a> {
    /// A password for this account (and host, when the prompt says it).
    Named { user: &'a str, host: &'a str },
    /// A password, without saying whose.
    Bare,
    /// Not a prompt for a password.
    Other,
}

fn named(destination: &str) -> Prompt<'_> {
    match destination.trim_matches(['(', ')']).split_once('@') {
        Some((user, host)) if !user.is_empty() && !host.is_empty() => Prompt::Named { user, host },
        _ => Prompt::Other,
    }
}

/// Reads a prompt line: "user@host's password:", "(user@host) Password:", "Password for user:",
/// "Password for user@host:", "Password:".
fn classify(line: &str) -> Prompt<'_> {
    if !looks_like_password_prompt(line) {
        return Prompt::Other;
    }
    let line = line.trim();
    // Same byte offsets as `line`, so a position found here is a position there.
    let lower = line.to_ascii_lowercase();
    if let Some(at) = lower.find("'s password") {
        return named(line[..at].split_whitespace().last().unwrap_or(""));
    }
    if lower.starts_with('(') {
        if let Some(end) = line.find(')') {
            return named(&line[..=end]);
        }
    }
    if let Some(at) = lower.find("password for ") {
        let who = line[at + "password for ".len()..]
            .trim_end_matches(':')
            .trim();
        return match who.split_once('@') {
            Some(_) => named(who),
            None if !who.is_empty() => Prompt::Named {
                user: who,
                host: "",
            },
            None => Prompt::Other,
        };
    }
    Prompt::Bare
}

/// Whether the host a prompt names is ours: ssh prints it as given, an IPv6 address without the
/// brackets we may have it in.
fn same_host(prompt: &str, ours: &str) -> bool {
    let plain = |host: &str| {
        host.trim_matches(['[', ']'])
            .trim_end_matches('.')
            .to_ascii_lowercase()
    };
    plain(prompt) == plain(ours)
}

/// Whether `line`, the text at the cursor, is ssh asking for a password: "user@host's
/// password:", "Password:", "Password for user@host:". Prompts for something else that happens
/// to contain the word (a key passphrase, a new or retyped password) are not.
pub fn looks_like_password_prompt(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty() || line.len() > 200 || !line.ends_with(':') {
        return false;
    }
    let lower = line.to_lowercase();
    lower.contains("password")
        && ![
            "passphrase",
            "sudo",
            "new ",
            "old ",
            "current ",
            "retype",
            "confirm",
            "verification",
        ]
        .iter()
        .any(|other| lower.contains(other))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(deadline: Instant, through_jump: bool) -> PendingPassword {
        PendingPassword::with_deadline(
            Zeroizing::new("hunter2".into()),
            0,
            "alice",
            "server.example.org",
            through_jump,
            deadline,
        )
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[test]
    fn a_pending_password_is_typed_into_its_own_pane_at_its_own_prompt_only() {
        let p = pending(soon(), false);
        assert!(p.fits(0, "alice@server.example.org's password: "));
        assert!(
            p.fits(0, "ALICE@SERVER.example.org's password:"),
            "case does not matter"
        );
        assert!(p.fits(0, "Password:"), "a prompt that names nobody");
        assert!(p.fits(0, "(alice@server.example.org) Password: "));
        assert!(p.fits(0, "Password for alice@server.example.org:"));
        assert!(p.fits(0, "Password for alice:"));
        assert!(!p.fits(1, "Password:"), "another pane");
        assert!(!p.fits(0, "Are you sure you want to continue connecting (yes/no)?"));
        assert!(!p.fits(0, "alice@desktop:~$ "));
        assert_eq!(&*p.keystrokes(), b"hunter2\r");
    }

    #[test]
    fn the_password_of_a_host_is_not_typed_at_another_hosts_prompt() {
        let p = pending(soon(), false);
        // A jump host, another account, a local sudo.
        assert!(!p.fits(0, "jumpuser@bastion.example.org's password:"));
        assert!(!p.fits(0, "root@server.example.org's password:"));
        assert!(!p.fits(0, "alice@bastion's password:"));
        assert!(!p.fits(0, "[sudo] password for alice:"));
        assert!(!p.fits(0, "(root@server.example.org) Password:"));
        assert!(!p.fits(0, "Password for root:"));
    }

    #[test]
    fn a_nameless_prompt_is_not_answered_when_the_connection_goes_through_a_jump_host() {
        let p = pending(soon(), true);
        assert!(!p.fits(0, "Password:"));
        assert!(p.fits(0, "alice@server.example.org's password:"));
        assert!(!p.fits(0, "jump@bastion's password:"));
    }

    #[test]
    fn prompts_are_read_as_ssh_prints_them() {
        assert_eq!(
            classify("alice@host's password: "),
            Prompt::Named {
                user: "alice",
                host: "host"
            }
        );
        assert_eq!(
            classify("alice@fe80::1's password:"),
            Prompt::Named {
                user: "alice",
                host: "fe80::1"
            }
        );
        assert_eq!(classify("Password:"), Prompt::Bare);
        assert_eq!(classify("hello"), Prompt::Other);
        assert!(same_host("::1", "[::1]"));
        assert!(same_host("Example.ORG.", "example.org"));
        assert!(!same_host("example.org", "example.com"));
    }

    #[test]
    fn a_pending_password_runs_out() {
        let now = Instant::now();
        assert!(!pending(now + Duration::from_secs(5), false).expired(now));
        assert!(pending(now - Duration::from_secs(1), false).expired(now));
        let fresh = PendingPassword::new(Zeroizing::new("x".into()), 0, "u", "h", false);
        assert!(!fresh.expired(now));
        assert!(fresh.expired(now + PROMPT_WINDOW + Duration::from_secs(1)));
    }

    #[test]
    fn password_prompts_are_told_from_other_lines() {
        for prompt in [
            "alice@host's password:",
            "root@192.0.2.10's password: ",
            "Password:",
            "password:",
            "Password for alice@host:",
            "(alice@host) Password:",
        ] {
            assert!(looks_like_password_prompt(prompt), "{prompt:?}");
        }
        for other in [
            "",
            "Enter passphrase for key '/home/u/.ssh/id_ed25519':",
            "New password:",
            "Retype new password:",
            "Current password:",
            "Old password:",
            "Verification code:",
            "[sudo] password for alice:",
            "Last login: Sat Oct 31 password",
            "the password is wrong, try again",
            "alice@desktop:~$ ",
            "Permission denied, please try again.",
        ] {
            assert!(!looks_like_password_prompt(other), "{other:?}");
        }
        assert!(!looks_like_password_prompt(&format!(
            "{}password:",
            "x".repeat(300)
        )));
    }

    #[test]
    fn key_passphrase_prompt_must_name_one_exact_absolute_key() {
        assert_eq!(
            identity_passphrase_prompt("Enter passphrase for key '/home/me/.ssh/id_ed25519':   "),
            Some(PathBuf::from("/home/me/.ssh/id_ed25519"))
        );
        assert_eq!(
            identity_passphrase_prompt(
                "Enter passphrase for key '/home/me/.ssh/../.ssh/id_ed25519':"
            ),
            None
        );
        // A prompt that the server sends is shown by ssh with a "(user@host) " prefix.
        assert_eq!(
            identity_passphrase_prompt(
                "(me@host) Enter passphrase for key '/home/me/.ssh/id_ed25519':"
            ),
            None
        );
        for rejected in [
            "Enter passphrase:",
            "Enter PIN for authenticator:",
            "Enter passphrase for key 'relative':",
            "prefix Enter passphrase for key '/key':",
            "Enter passphrase for key '/another': suffix",
        ] {
            assert_eq!(identity_passphrase_prompt(rejected), None, "{rejected}");
        }
    }

    #[test]
    fn pending_key_passphrase_is_bound_to_its_pane_and_key() {
        let pending = PendingIdentityPassphrase {
            host: "web".into(),
            identity_file: PathBuf::from("/home/me/.ssh/id_ed25519"),
            pane: 4,
            deadline: soon(),
        };
        assert!(pending.fits(4, "Enter passphrase for key '/home/me/.ssh/id_ed25519':"));
        assert!(!pending.fits(3, "Enter passphrase for key '/home/me/.ssh/id_ed25519':"));
        assert!(!pending.fits(4, "Enter passphrase for key '/home/me/.ssh/other':"));
        assert_eq!(pending.host(), "web");
    }
}
