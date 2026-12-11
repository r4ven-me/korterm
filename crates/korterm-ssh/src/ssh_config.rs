//! Changing `~/.ssh/config` in place. The file is the user's, so only the lines of the host
//! being changed are touched, and only the keys the manager knows (`HostName`, `User`, `Port`,
//! `IdentityFile`, `ProxyJump`). Comments, other keys, other blocks, the line ending style and
//! the indentation stay as they are.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{expand_home, strip_comment, Error, Host};

/// Keys written for a host, in the order they are added. Lower case, as they are compared.
const KEYS: [&str; 5] = ["hostname", "user", "port", "identityfile", "proxyjump"];
/// How a key is spelled when it is added.
const SPELLING: [&str; 5] = ["HostName", "User", "Port", "IdentityFile", "ProxyJump"];
const DEFAULT_INDENT: &str = "    ";

/// What is left of a line without its line ending.
fn body(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn eol(line: &str) -> &str {
    &line[body(line).len()..]
}

fn lines(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_string).collect()
}

/// The ending the file uses, from its first line that has one.
fn line_ending(lines: &[String]) -> &'static str {
    match lines.iter().map(|l| eol(l)).find(|e| !e.is_empty()) {
        Some("\r\n") => "\r\n",
        _ => "\n",
    }
}

struct Parts<'a> {
    indent: &'a str,
    key: &'a str,
    /// Whitespace and `=` between the key and the value.
    sep: &'a str,
    value: &'a str,
    /// The trailing `# comment`, if any.
    comment: &'a str,
}

/// A line split into its parts; none for a blank line or a comment.
fn split(line: &str) -> Option<Parts<'_>> {
    let text = body(line);
    let code = strip_comment(text);
    let comment = &text[code.len()..];
    let code = code.trim_end();
    let rest = code.trim_start();
    if rest.is_empty() {
        return None;
    }
    let indent = &code[..code.len() - rest.len()];
    let key_end = rest
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(rest.len());
    let after = &rest[key_end..];
    let value = after.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
    Some(Parts {
        indent,
        key: &rest[..key_end],
        sep: &after[..after.len() - value.len()],
        value,
        comment,
    })
}

fn unquote(value: &str) -> &str {
    value.trim().trim_matches('"')
}

fn quote(value: &str) -> String {
    if value.contains(char::is_whitespace) {
        format!("\"{value}\"")
    } else {
        value.to_string()
    }
}

/// A `Host` block: its names, its first line and the line after its last key line.
struct Block {
    names: Vec<String>,
    head: usize,
    end: usize,
}

fn blocks(lines: &[String]) -> Vec<Block> {
    let mut out = Vec::new();
    let mut current: Option<Block> = None;
    for (i, line) in lines.iter().enumerate() {
        let Some(parts) = split(line) else { continue };
        match parts.key.to_ascii_lowercase().as_str() {
            "host" => {
                out.extend(current.take());
                current = Some(Block {
                    names: parts
                        .value
                        .split_whitespace()
                        .map(|n| unquote(n).to_string())
                        .collect(),
                    head: i,
                    end: i + 1,
                });
            }
            // What follows an `Include` is not the host's: the included file may start hosts.
            "match" | "include" => out.extend(current.take()),
            _ => {
                if let Some(block) = current.as_mut() {
                    block.end = i + 1;
                }
            }
        }
    }
    out.extend(current);
    out
}

/// The block that is for this host alone.
fn single(lines: &[String], name: &str) -> Option<Block> {
    blocks(lines)
        .into_iter()
        .find(|b| b.names.len() == 1 && b.names[0] == name)
}

/// Whether a `Host` line names `name`, alone or together with others.
pub fn has_host(text: &str, name: &str) -> bool {
    blocks(&lines(text))
        .iter()
        .any(|b| b.names.iter().any(|n| n == name))
}

/// Whether `name` has a block of its own, which can be changed without changing other hosts.
pub fn is_editable(text: &str, name: &str) -> bool {
    single(&lines(text), name).is_some()
}

/// A name that can stand on a `Host` line as one plain pattern.
pub fn check_alias(name: &str) -> Result<(), Error> {
    if name.is_empty() {
        return Err(Error::Invalid("host name is empty".into()));
    }
    if name.starts_with('-') {
        return Err(Error::Invalid("host name must not start with '-'".into()));
    }
    if let Some(c) = name
        .chars()
        .find(|c| c.is_whitespace() || c.is_control() || "*?!,\"'#=@/\\:".contains(*c))
    {
        return Err(Error::Invalid(format!(
            "host name must not contain {}",
            if c.is_control() || c.is_whitespace() {
                "spaces or control characters".to_string()
            } else {
                format!("'{c}'")
            }
        )));
    }
    Ok(())
}

/// The value each managed key should have for `host`, `None` when the key should be absent.
fn wanted(host: &Host, home: &Path) -> [Option<String>; 5] {
    let tilde = |p: &Path| match p.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    };
    [
        Some(host.host.clone()),
        host.user.clone(),
        host.port.map(|p| p.to_string()),
        host.identity_file.as_deref().map(tilde),
        host.jump.clone(),
    ]
}

/// Whether the value in the file already means `want`.
fn same(key: usize, current: &str, want: &str, home: &Path) -> bool {
    if KEYS[key] == "identityfile" {
        expand_home(current, home) == expand_home(want, home)
    } else {
        current == want
    }
}

/// Whether the importer would have kept this value, so that the form showed it. A value it left
/// out (a relative key path, a `%d` token, `ProxyJump none`, a bad port) must not be removed
/// when the form comes back without it.
fn representable(key: usize, value: &str, home: &Path) -> bool {
    match KEYS[key] {
        "identityfile" => expand_home(value, home).is_absolute() && !value.contains('%'),
        "proxyjump" => !value.eq_ignore_ascii_case("none"),
        "port" => value.parse::<u16>().is_ok_and(|p| p != 0),
        _ => true,
    }
}

fn host_line(name: &str, eol: &str) -> String {
    format!("Host {}{eol}", quote(name))
}

/// Changes the block of `host.name`, or adds one at the end. Fails when the name is shared with
/// other hosts on one `Host` line.
pub fn upsert(text: &str, host: &Host, home: &Path) -> Result<String, Error> {
    check_alias(&host.name)?;
    // Whatever the caller checked, nothing unvetted goes into the user's file.
    host.validate()?;
    let mut all = lines(text);
    let ending = line_ending(&all);
    let wants = wanted(host, home);

    let Some(block) = single(&all, &host.name) else {
        if has_host(text, &host.name) {
            return Err(Error::Invalid(format!(
                "'{}' shares a Host line with other hosts; edit ~/.ssh/config by hand",
                host.name
            )));
        }
        let mut chunk = vec![host_line(&host.name, ending)];
        for (i, want) in wants.iter().enumerate() {
            if let Some(value) = want {
                chunk.push(format!(
                    "{DEFAULT_INDENT}{} {}{ending}",
                    SPELLING[i],
                    quote(value)
                ));
            }
        }
        // `ssh` uses the first value it finds, so a new host goes before the first block with a
        // wildcard (`Host *`); after it, the wildcard's settings would win over the host's own.
        let wildcard = blocks(&all)
            .into_iter()
            .find(|b| b.names.iter().any(|n| n.contains(['*', '?', '!'])));
        match wildcard {
            Some(block) => {
                if block.head > 0 && !body(&all[block.head - 1]).trim().is_empty() {
                    chunk.insert(0, ending.to_string());
                }
                chunk.push(ending.to_string());
                all.splice(block.head..block.head, chunk);
            }
            None => {
                // At the end, after a blank line.
                match all.last_mut() {
                    Some(last) if eol(last).is_empty() => last.push_str(ending),
                    _ => {}
                }
                if all.last().is_some_and(|l| !body(l).trim().is_empty()) {
                    all.push(ending.to_string());
                }
                all.extend(chunk);
            }
        }
        return Ok(all.concat());
    };

    let mut rewritten: Vec<String> = Vec::new();
    let mut seen = [false; 5];
    let mut indent: Option<String> = None;
    for (i, line) in all.iter().enumerate().take(block.end).skip(block.head) {
        let parts = if i == block.head { None } else { split(line) };
        let Some(parts) = parts else {
            rewritten.push(line.clone());
            continue;
        };
        indent.get_or_insert_with(|| parts.indent.to_string());
        let Some(k) = KEYS
            .iter()
            .position(|key| parts.key.eq_ignore_ascii_case(key))
        else {
            rewritten.push(line.clone());
            continue;
        };
        match &wants[k] {
            // Cleared in the form: the first line of the key goes, if the form could have
            // shown it. A value the form never showed, and later copies, stay.
            None => {
                if seen[k] || !representable(k, unquote(parts.value), home) {
                    rewritten.push(line.clone());
                }
                seen[k] = true;
            }
            Some(want) => {
                // `ssh` uses the first value of a key; later copies are left alone.
                if seen[k] || same(k, unquote(parts.value), want, home) {
                    rewritten.push(line.clone());
                } else {
                    let comment = if parts.comment.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", parts.comment)
                    };
                    rewritten.push(format!(
                        "{}{}{}{}{}{}",
                        parts.indent,
                        parts.key,
                        parts.sep,
                        quote(want),
                        comment,
                        eol(line)
                    ));
                }
                seen[k] = true;
            }
        }
    }
    // Keys the block did not have yet.
    let indent = indent.unwrap_or_else(|| DEFAULT_INDENT.to_string());
    for (k, want) in wants.iter().enumerate() {
        let Some(value) = want else { continue };
        // The alias is the address when no `HostName` says otherwise.
        if seen[k] || (k == 0 && *value == host.name) {
            continue;
        }
        if let Some(last) = rewritten.last_mut() {
            if eol(last).is_empty() {
                last.push_str(ending);
            }
        }
        rewritten.push(format!("{indent}{} {}{ending}", SPELLING[k], quote(value)));
    }
    all.splice(block.head..block.end, rewritten);
    Ok(all.concat())
}

/// Renames the block of `old`. Fails when `new` is taken or `old` has no block of its own.
pub fn rename(text: &str, old: &str, new: &str) -> Result<String, Error> {
    check_alias(new)?;
    if old == new {
        return Ok(text.to_string());
    }
    let mut all = lines(text);
    if has_host(text, new) {
        return Err(Error::Invalid(format!("host '{new}' already exists")));
    }
    let Some(block) = single(&all, old) else {
        return Err(Error::Invalid(format!(
            "host '{old}' has no Host line of its own in ~/.ssh/config"
        )));
    };
    let line = &all[block.head];
    let Some(parts) = split(line) else {
        return Err(Error::Invalid("not a Host line".into()));
    };
    let comment = if parts.comment.is_empty() {
        String::new()
    } else {
        format!("  {}", parts.comment)
    };
    all[block.head] = format!(
        "{}{}{}{}{}{}",
        parts.indent,
        parts.key,
        parts.sep,
        quote(new),
        comment,
        eol(line)
    );
    // Hosts that jump through the renamed one would otherwise point at nothing.
    for line in all.iter_mut() {
        let Some(parts) = split(line) else { continue };
        if !parts.key.eq_ignore_ascii_case("proxyjump") {
            continue;
        }
        let value = unquote(parts.value);
        let rewritten = value
            .split(',')
            .map(|hop| rewrite_hop(hop, old, new).unwrap_or_else(|| hop.to_string()))
            .collect::<Vec<_>>()
            .join(",");
        if rewritten != value {
            let comment = if parts.comment.is_empty() {
                String::new()
            } else {
                format!("  {}", parts.comment)
            };
            *line = format!(
                "{}{}{}{}{}{}",
                parts.indent,
                parts.key,
                parts.sep,
                rewritten,
                comment,
                eol(line)
            );
        }
    }
    Ok(all.concat())
}

/// `hop` (`[user@]host[:port]`) with `old` as its host replaced by `new`; none when it is another.
fn rewrite_hop(hop: &str, old: &str, new: &str) -> Option<String> {
    let (user, rest) = match hop.split_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, hop),
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') && port.chars().all(|c| c.is_ascii_digit()) => {
            (host, Some(port))
        }
        _ => (rest, None),
    };
    if host != old {
        return None;
    }
    Some(format!(
        "{}{new}{}",
        user.map(|u| format!("{u}@")).unwrap_or_default(),
        port.map(|p| format!(":{p}")).unwrap_or_default()
    ))
}

/// Removes the block of `name` (its `Host` line down to its last key line). Comments above it
/// stay.
pub fn remove(text: &str, name: &str) -> Result<String, Error> {
    let mut all = lines(text);
    let Some(block) = single(&all, name) else {
        return Err(Error::Invalid(format!(
            "host '{name}' has no Host line of its own in ~/.ssh/config"
        )));
    };
    let mut stop = block.end;
    while stop < all.len() && body(&all[stop]).trim().is_empty() {
        stop += 1;
    }
    let after_blank = block.head == 0 || body(&all[block.head - 1]).trim().is_empty();
    // The blank lines that followed go too when blank lines come before, so two blocks never end
    // up with a double gap; otherwise they become the separator.
    let end = if after_blank { stop } else { block.end };
    let at_end = stop == all.len();
    all.drain(block.head..end);
    if at_end {
        // The last block went: do not leave a blank tail behind it.
        while all.last().is_some_and(|l| body(l).trim().is_empty()) {
            all.pop();
        }
    }
    Ok(all.concat())
}

/// Moves `name`'s block next to `target`'s: just before it, or just after when `after` is true.
/// Only the moved block's own lines move; a blank line that happened to separate two blocks is
/// left where it was, as the rest of this module only ever touches the lines a change needs.
/// Fails when `name` or `target` has no block of its own, as `rename` and `remove` do.
pub fn reorder(text: &str, name: &str, target: &str, after: bool) -> Result<String, Error> {
    if name == target {
        return Ok(text.to_string());
    }
    let all = lines(text);
    let Some(moved) = single(&all, name) else {
        return Err(Error::Invalid(format!(
            "host '{name}' has no Host line of its own in ~/.ssh/config"
        )));
    };
    if single(&all, target).is_none() {
        return Err(Error::Invalid(format!(
            "host '{target}' has no Host line of its own in ~/.ssh/config"
        )));
    }
    let chunk: Vec<String> = all[moved.head..moved.end].to_vec();
    let mut rest = all;
    rest.drain(moved.head..moved.end);
    // Found again in `rest`, now that the move has shifted everything after `moved` back.
    let dest = single(&rest, target).expect("checked above, and only `moved` was removed");
    let at = if after { dest.end } else { dest.head };
    rest.splice(at..at, chunk);
    Ok(rest.concat())
}

/// The file's text; a missing file is empty.
pub fn read(path: &Path) -> Result<String, Error> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

static BACKED_UP: AtomicBool = AtomicBool::new(false);

/// Writes the config, with a copy of the old file the first time in this run.
pub fn save(path: &Path, text: &str) -> Result<(), Error> {
    let first = !BACKED_UP.load(Ordering::SeqCst);
    write(path, text, first)?;
    // Only a write that went through counts: a failed first one still owes the backup.
    BACKED_UP.store(true, Ordering::SeqCst);
    Ok(())
}

/// Replaces `path` atomically (temporary file in the same directory, synced, then renamed).
/// The file keeps its permissions and, when `path` is a symlink, stays a symlink. With `backup`
/// the old file is first copied next to it as `<name>.korterm.bak`.
pub fn write(path: &Path, text: &str, backup: bool) -> Result<(), Error> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mode = fs::metadata(&target)
        .map(|m| m.permissions().mode() & 0o7777)
        .unwrap_or(0o600);
    if let Some(dir) = target.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".into());
    if backup && target.exists() {
        fs::copy(
            &target,
            target.with_file_name(format!("{name}.korterm.bak")),
        )?;
    }
    let tmp = target.with_file_name(format!("{name}.korterm.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let written = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        // The umask may have taken bits off.
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp, &target)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(written?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const HOME: &str = "/home/me";

    fn home() -> &'static Path {
        Path::new(HOME)
    }

    fn host(name: &str, address: &str) -> Host {
        Host {
            name: name.into(),
            host: address.into(),
            ..Host::default()
        }
    }

    const SAMPLE: &str = "\
# my servers
Host web
    HostName 10.0.0.5   # primary
    User deploy
    ForwardAgent yes
    IdentityFile ~/.ssh/id_web

Host *
    ServerAliveInterval 30

Host db
    HostName db.lan
";

    #[test]
    fn unchanged_host_leaves_the_text_untouched() {
        let h = Host {
            user: Some("deploy".into()),
            identity_file: Some(PathBuf::from("/home/me/.ssh/id_web")),
            ..host("web", "10.0.0.5")
        };
        assert_eq!(upsert(SAMPLE, &h, home()).unwrap(), SAMPLE);
    }

    #[test]
    fn changing_a_value_keeps_comments_and_other_keys() {
        let h = Host {
            user: Some("root".into()),
            port: Some(2200),
            identity_file: Some(PathBuf::from("/home/me/.ssh/id_web")),
            ..host("web", "10.0.0.9")
        };
        let out = upsert(SAMPLE, &h, home()).unwrap();
        assert!(out.contains("    HostName 10.0.0.9  # primary\n"), "{out}");
        assert!(out.contains("    User root\n"));
        assert!(out.contains("    ForwardAgent yes\n"));
        assert!(out.contains("    Port 2200\n"));
        assert!(out.contains("# my servers\n"));
        assert!(out.contains("Host *\n    ServerAliveInterval 30\n"));
        assert!(out.contains("Host db\n    HostName db.lan\n"));
        // The new key goes after the block's last key line, before the blank line.
        assert!(
            out.contains("IdentityFile ~/.ssh/id_web\n    Port 2200\n\nHost *"),
            "{out}"
        );
    }

    #[test]
    fn clearing_a_field_removes_its_line() {
        let h = host("web", "10.0.0.5");
        let out = upsert(SAMPLE, &h, home()).unwrap();
        assert!(!out.contains("User deploy"));
        assert!(!out.contains("IdentityFile"));
        assert!(out.contains("ForwardAgent yes"));
    }

    #[test]
    fn new_host_is_appended_after_a_blank_line() {
        let h = Host {
            user: Some("me".into()),
            port: Some(22),
            jump: Some("web".into()),
            ..host("new", "n.lan")
        };
        let plain = "Host a\n    HostName a.lan\n";
        let out = upsert(plain, &h, home()).unwrap();
        assert_eq!(
            out,
            "Host a\n    HostName a.lan\n\nHost new\n    HostName n.lan\n    User me\n    Port 22\n    ProxyJump web\n"
        );
    }

    #[test]
    fn a_new_host_goes_before_the_wildcard_block() {
        let out = upsert(SAMPLE, &host("new", "n.lan"), home()).unwrap();
        assert!(
            out.contains("IdentityFile ~/.ssh/id_web\n\nHost new\n    HostName n.lan\n\nHost *\n"),
            "{out}"
        );
        // At the very top there is nothing to separate from.
        let out = upsert("Host *\n  User x\n", &host("new", "n.lan"), home()).unwrap();
        assert_eq!(out, "Host new\n    HostName n.lan\n\nHost *\n  User x\n");
    }

    #[test]
    fn values_the_form_never_showed_are_not_removed() {
        let text = "Host web\n    HostName w.lan\n    IdentityFile id_rsa\n    IdentityFile ~/.ssh/a\n    ProxyJump none\n    Port 0\n";
        // The form shows no key (the first one is relative) and no jump, and comes back as it was.
        let out = upsert(text, &host("web", "w.lan"), home()).unwrap();
        assert_eq!(out, text);
    }

    #[test]
    fn clearing_removes_only_the_line_the_form_showed() {
        let text =
            "Host web\n    HostName w.lan\n    IdentityFile ~/.ssh/a\n    IdentityFile ~/.ssh/b\n";
        let out = upsert(text, &host("web", "w.lan"), home()).unwrap();
        assert_eq!(
            out,
            "Host web\n    HostName w.lan\n    IdentityFile ~/.ssh/b\n"
        );
    }

    #[test]
    fn an_include_ends_the_block() {
        let text = "Host a\n    User u\nInclude ~/.ssh/conf.d/*\n";
        let out = remove(text, "a").unwrap();
        assert_eq!(out, "Include ~/.ssh/conf.d/*\n");
        let h = Host {
            user: Some("u".into()),
            port: Some(22),
            ..host("a", "a")
        };
        let out = upsert(text, &h, home()).unwrap();
        assert_eq!(
            out,
            "Host a\n    User u\n    Port 22\nInclude ~/.ssh/conf.d/*\n"
        );
    }

    #[test]
    fn upsert_refuses_values_that_would_start_another_directive() {
        let h = Host {
            identity_file: Some("/x\nProxyCommand touch /tmp/pwn".into()),
            ..host("a", "a.lan")
        };
        assert!(upsert("", &h, home()).is_err());
    }

    #[test]
    fn renaming_a_host_follows_the_hosts_that_jump_through_it() {
        let text = "Host bastion\n    HostName b.lan\nHost web\n    ProxyJump bastion\nHost db\n    ProxyJump me@bastion:2222,other  # via\nHost x\n    ProxyJump bastion2\n";
        let out = rename(text, "bastion", "gate").unwrap();
        assert!(out.contains("Host gate\n"));
        assert!(out.contains("Host web\n    ProxyJump gate\n"));
        assert!(out.contains("    ProxyJump me@gate:2222,other  # via\n"));
        assert!(
            out.contains("    ProxyJump bastion2\n"),
            "a longer name is another host"
        );
    }

    #[test]
    fn appending_to_a_file_without_a_final_newline_or_to_an_empty_one() {
        let out = upsert("Host a\n    HostName a.lan", &host("b", "b.lan"), home()).unwrap();
        assert_eq!(
            out,
            "Host a\n    HostName a.lan\n\nHost b\n    HostName b.lan\n"
        );
        let out = upsert("", &host("b", "b.lan"), home()).unwrap();
        assert_eq!(out, "Host b\n    HostName b.lan\n");
    }

    #[test]
    fn adding_a_key_to_a_last_block_without_a_final_newline() {
        let h = Host {
            user: Some("u".into()),
            ..host("a", "a.lan")
        };
        let out = upsert("Host a\n    HostName a.lan", &h, home()).unwrap();
        assert_eq!(out, "Host a\n    HostName a.lan\n    User u\n");
    }

    #[test]
    fn crlf_files_stay_crlf() {
        let text = "Host a\r\n    HostName a.lan\r\n";
        let h = Host {
            user: Some("u".into()),
            ..host("a", "a.lan")
        };
        let out = upsert(text, &h, home()).unwrap();
        assert_eq!(out, "Host a\r\n    HostName a.lan\r\n    User u\r\n");
        let out = upsert(text, &host("b", "b.lan"), home()).unwrap();
        assert!(
            out.ends_with("\r\nHost b\r\n    HostName b.lan\r\n"),
            "{out:?}"
        );
    }

    #[test]
    fn alias_is_the_address_without_a_hostname_line() {
        let out = upsert("", &host("box", "box"), home()).unwrap();
        assert_eq!(out, "Host box\n    HostName box\n");
        let out = upsert(
            "Host box\n    User u\n",
            &Host {
                user: Some("u".into()),
                ..host("box", "box")
            },
            home(),
        )
        .unwrap();
        assert_eq!(out, "Host box\n    User u\n");
    }

    #[test]
    fn a_shared_host_line_is_refused() {
        let text = "Host a b\n    User u\n";
        assert!(!is_editable(text, "a"));
        assert!(has_host(text, "b"));
        assert!(upsert(text, &host("a", "a.lan"), home()).is_err());
        assert!(remove(text, "a").is_err());
        assert!(rename(text, "a", "c").is_err());
    }

    #[test]
    fn rename_changes_only_the_host_line() {
        let out = rename(SAMPLE, "web", "front").unwrap();
        assert!(out.contains("Host front\n    HostName 10.0.0.5"));
        assert_eq!(out.replace("front", "web"), SAMPLE);
        assert!(rename(SAMPLE, "web", "db").is_err());
        assert!(rename(SAMPLE, "nope", "x").is_err());
        assert!(rename(SAMPLE, "web", "bad name").is_err());
    }

    #[test]
    fn remove_takes_the_block_and_its_gap() {
        let out = remove(SAMPLE, "web").unwrap();
        assert_eq!(
            out,
            "# my servers\n\nHost *\n    ServerAliveInterval 30\n\nHost db\n    HostName db.lan\n"
        );
        let out = remove(SAMPLE, "db").unwrap();
        assert_eq!(
            out,
            SAMPLE
                .strip_suffix("\nHost db\n    HostName db.lan\n")
                .unwrap()
        );
        assert!(remove(SAMPLE, "nope").is_err());
    }

    #[test]
    fn reorder_moves_only_the_named_blocks_own_lines() {
        let out = reorder(SAMPLE, "db", "web", false).unwrap();
        assert_eq!(
            out,
            "# my servers\nHost db\n    HostName db.lan\nHost web\n    HostName 10.0.0.5   # primary\n    User deploy\n    ForwardAgent yes\n    IdentityFile ~/.ssh/id_web\n\nHost *\n    ServerAliveInterval 30\n\n"
        );
        assert!(has_host(&out, "db") && has_host(&out, "web"));

        let out = reorder(SAMPLE, "web", "db", true).unwrap();
        assert_eq!(
            out,
            "# my servers\n\nHost *\n    ServerAliveInterval 30\n\nHost db\n    HostName db.lan\nHost web\n    HostName 10.0.0.5   # primary\n    User deploy\n    ForwardAgent yes\n    IdentityFile ~/.ssh/id_web\n"
        );
    }

    #[test]
    fn reorder_next_to_itself_changes_nothing() {
        assert_eq!(reorder(SAMPLE, "web", "web", false).unwrap(), SAMPLE);
    }

    #[test]
    fn reorder_fails_without_a_block_of_its_own_on_either_side() {
        assert!(reorder(SAMPLE, "nope", "web", false).is_err());
        assert!(reorder(SAMPLE, "web", "nope", false).is_err());
    }

    #[test]
    fn match_blocks_end_a_host_block() {
        let text = "Host a\n    User u\nMatch host x\n    User other\n";
        let out = upsert(
            text,
            &Host {
                user: Some("v".into()),
                ..host("a", "a")
            },
            home(),
        )
        .unwrap();
        assert_eq!(out, "Host a\n    User v\nMatch host x\n    User other\n");
    }

    #[test]
    fn names_are_checked() {
        for bad in [
            "", "a b", "-x", "a*", "a,b", "a\"b", "a#b", "a\nb", "a@b", "a/b", "ssh://x", "a:b",
        ] {
            assert!(check_alias(bad).is_err(), "{bad:?}");
        }
        for ok in ["web-1", "a.b.c", "4bode", "gitea.home.lan"] {
            assert!(check_alias(ok).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn write_keeps_mode_symlink_and_makes_one_backup() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("korterm-sshcfg-{}", std::process::id()));
        let real = dir.join("real").join("config");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "old\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        let link = dir.join("config");
        symlink(&real, &link).unwrap();

        write(&link, "new\n", true).unwrap();

        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "new\n");
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(
            fs::read_to_string(real.with_file_name("config.korterm.bak")).unwrap(),
            "old\n"
        );
        write(&link, "newer\n", false).unwrap();
        assert_eq!(
            fs::read_to_string(real.with_file_name("config.korterm.bak")).unwrap(),
            "old\n"
        );
        let names: Vec<_> = fs::read_dir(real.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writing_a_new_file_is_private() {
        let dir = std::env::temp_dir().join(format!("korterm-sshcfg-new-{}", std::process::id()));
        let path = dir.join(".ssh").join("config");
        write(&path, "Host a\n", true).unwrap();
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
        let _ = fs::remove_dir_all(&dir);
    }
}
