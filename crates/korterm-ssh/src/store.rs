//! The host list as the panel sees it: the hosts of `~/.ssh/config` plus the groups of
//! `hosts.yaml`, and the operations that change them. Every operation reads the files again
//! first, so it works on what is on disk, not on what a window showed a while ago.

use std::fs;
use std::path::{Path, PathBuf};

use crate::meta::{IdentityPassphrase, Meta, PasswordWhere};
use crate::ssh_config;
use crate::{default_path, import_ssh_config, Error, Host};

/// Where the two files are.
#[derive(Debug, Clone)]
pub struct Paths {
    pub ssh_config: PathBuf,
    pub meta: PathBuf,
    pub home: PathBuf,
}

impl Paths {
    /// `~/.ssh/config` under `home`, and `hosts.yaml` in `config_dir`.
    pub fn new(config_dir: &Path, home: &Path) -> Self {
        Self {
            ssh_config: home.join(".ssh").join("config"),
            meta: default_path(config_dir),
            home: home.to_path_buf(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// With `group` filled in from `hosts.yaml`.
    pub host: Host,
    /// False for a host that shares its `Host` line with others.
    pub editable: bool,
    /// Where its password is kept, if it has one saved.
    pub password: Option<PasswordWhere>,
    /// A keyring passphrase bound to the exact identity file, if configured.
    pub identity_passphrase: Option<IdentityPassphrase>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub entries: Vec<Entry>,
    pub meta: Meta,
    /// Hosts of the SSH config that could not be listed, and why.
    pub notes: Vec<String>,
}

impl Inventory {
    pub fn load(paths: &Paths) -> Result<Self, Error> {
        let text = ssh_config::read(&paths.ssh_config)?;
        let imported = import_ssh_config(&text, &paths.home);
        // A hosts.yaml that cannot be read must not hide the hosts of the SSH config.
        let mut notes = imported.notes.clone();
        let meta = match Meta::load(&paths.meta) {
            Ok(loaded) => loaded.meta,
            Err(err) => {
                notes.push(format!("{}: {err}", paths.meta.display()));
                Meta::default()
            }
        };
        let entries = imported
            .hosts
            .into_iter()
            .map(|mut host| {
                host.group = meta.group_of(&host.name).map(str::to_string);
                let editable = !imported.read_only.contains(&host.name);
                let password = meta.password_of(&host.name);
                let identity_passphrase = meta.identity_passphrase_of(&host.name).cloned();
                Entry {
                    host,
                    editable,
                    password,
                    identity_passphrase,
                }
            })
            .collect();
        Ok(Self {
            entries,
            meta,
            notes,
        })
    }

    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.host.name == name)
    }
}

/// What moving a first-version `hosts.yaml` (a full host list) to the current layout would do:
/// the hosts the SSH config does not have yet, which would be added to it, and the ones that
/// cannot be (names that do not fit on a `Host` line).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Migration {
    pub add: Vec<Host>,
    pub skipped: Vec<String>,
}

/// The migration an old `hosts.yaml` needs, or none for a current one. Nothing is changed.
pub fn pending_migration(paths: &Paths) -> Result<Option<Migration>, Error> {
    let loaded = Meta::load(&paths.meta)?;
    if loaded.legacy.is_empty() {
        return Ok(None);
    }
    let text = ssh_config::read(&paths.ssh_config)?;
    let mut migration = Migration::default();
    for host in loaded.legacy {
        if ssh_config::has_host(&text, &host.name) {
            continue;
        }
        if ssh_config::check_alias(&host.name).is_err() || host.validate().is_err() {
            migration.skipped.push(host.name);
        } else {
            migration.add.push(host);
        }
    }
    Ok(Some(migration))
}

/// Does the migration: adds the missing hosts to the SSH config, keeps the groups in the new
/// `hosts.yaml` and the old file as `hosts.yaml.bak` (written first, and never over an earlier
/// one). Returns how many hosts were added to the SSH config.
pub fn apply_migration(paths: &Paths) -> Result<usize, Error> {
    let loaded = Meta::load(&paths.meta)?;
    if loaded.legacy.is_empty() {
        return Ok(0);
    }
    let backup = paths.meta.with_extension("yaml.bak");
    if !backup.exists() {
        fs::copy(&paths.meta, &backup)?;
    }
    let mut text = ssh_config::read(&paths.ssh_config)?;
    let mut added = 0;
    for host in &loaded.legacy {
        if ssh_config::has_host(&text, &host.name)
            || ssh_config::check_alias(&host.name).is_err()
            || host.validate().is_err()
        {
            continue;
        }
        text = ssh_config::upsert(&text, host, &paths.home)?;
        added += 1;
    }
    if added > 0 {
        ssh_config::save(&paths.ssh_config, &text)?;
    }
    loaded.meta.save(&paths.meta)?;
    Ok(added)
}

fn restore_ssh_config(paths: &Paths, existed: bool, before: &str) -> Result<(), Error> {
    if existed {
        ssh_config::write(&paths.ssh_config, before, false)
    } else {
        match fs::remove_file(&paths.ssh_config) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.into()),
        }
    }
}

fn with_rollback_error(original: Error, rollback: Result<(), Error>) -> Error {
    match rollback {
        Ok(()) => original,
        Err(rollback) => Error::Invalid(format!(
            "{original}; restoring {} also failed: {rollback}",
            "~/.ssh/config"
        )),
    }
}

pub fn save_host(paths: &Paths, original: Option<&str>, host: &Host) -> Result<(), Error> {
    save_host_with_meta(paths, original, host, |_| Ok(()))
}

/// Saves a host and applies an additional metadata update in the same rollback boundary.
pub fn save_host_with_meta(
    paths: &Paths,
    original: Option<&str>,
    host: &Host,
    update: impl FnOnce(&mut Meta) -> Result<(), Error>,
) -> Result<(), Error> {
    host.validate()?;
    ssh_config::check_alias(&host.name)?;
    let existed = paths.ssh_config.exists();
    let before = ssh_config::read(&paths.ssh_config)?;
    let mut text = before.clone();
    match original {
        Some(old) => text = ssh_config::rename(&text, old, &host.name)?,
        None => {
            if ssh_config::has_host(&text, &host.name) {
                return Err(Error::Invalid(format!(
                    "host '{}' already exists",
                    host.name
                )));
            }
        }
    }
    let text = ssh_config::upsert(&text, host, &paths.home)?;
    ssh_config::save(&paths.ssh_config, &text)?;
    let meta = update_meta(paths, |meta| {
        if let Some(old) = original {
            meta.rename_host(old, &host.name);
        }
        meta.set_group(&host.name, host.group.as_deref());
        update(meta)
    });
    if let Err(err) = meta {
        return Err(with_rollback_error(
            err,
            restore_ssh_config(paths, existed, &before),
        ));
    }
    Ok(())
}

pub fn delete_host(paths: &Paths, name: &str) -> Result<(), Error> {
    let existed = paths.ssh_config.exists();
    let before = ssh_config::read(&paths.ssh_config)?;
    let text = ssh_config::remove(&before, name)?;
    ssh_config::save(&paths.ssh_config, &text)?;
    if let Err(err) = update_meta(paths, |meta| {
        meta.remove_host(name);
        Ok(())
    }) {
        return Err(with_rollback_error(
            err,
            restore_ssh_config(paths, existed, &before),
        ));
    }
    Ok(())
}

/// Moves a host's block in the SSH config next to another host's: just before it, or just after
/// when `after` is true. Host order is only ever the SSH config's own line order, so this never
/// touches `hosts.yaml`.
pub fn reorder_host(paths: &Paths, name: &str, target: &str, after: bool) -> Result<(), Error> {
    let text = ssh_config::read(&paths.ssh_config)?;
    let text = ssh_config::reorder(&text, name, target, after)?;
    ssh_config::save(&paths.ssh_config, &text)
}

/// Moves a host next to another one, as [`reorder_host`] does, and also makes it join that
/// host's group (or leave its group, for `None`). Writes the SSH config first, then
/// `hosts.yaml`; when the second write fails, the first is put back, as [`save_host`] does, so
/// the two never disagree.
pub fn reorder_and_regroup(
    paths: &Paths,
    name: &str,
    target: &str,
    after: bool,
    group: Option<&str>,
) -> Result<(), Error> {
    let before = ssh_config::read(&paths.ssh_config)?;
    let text = ssh_config::reorder(&before, name, target, after)?;
    ssh_config::save(&paths.ssh_config, &text)?;
    let meta = update_meta(paths, |meta| {
        meta.set_group(name, group);
        Ok(())
    });
    if let Err(err) = meta {
        let _ = ssh_config::write(&paths.ssh_config, &before, false);
        return Err(err);
    }
    Ok(())
}

/// Changes `hosts.yaml`: groups, colours and which group a host is in. A change that leaves the
/// file as it is writes nothing. A first-version file whose hosts are not all in the SSH config
/// yet is not touched: rewriting it would lose them.
pub fn update_meta(
    paths: &Paths,
    change: impl FnOnce(&mut Meta) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut loaded = Meta::load(&paths.meta)?;
    if !loaded.legacy.is_empty() {
        let waiting = pending_migration(paths)?.map_or(0, |m| m.add.len());
        if waiting > 0 {
            return Err(Error::Invalid(format!(
                "hosts.yaml still lists {waiting} host(s) of an older version that are not in \
                 ~/.ssh/config yet; accept moving them (the panel asks when it is opened) before changing groups"
            )));
        }
        apply_migration(paths)?;
        loaded = Meta::load(&paths.meta)?;
    }
    let before = loaded.meta.clone();
    let mut meta = loaded.meta;
    change(&mut meta)?;
    if meta == before {
        return Ok(());
    }
    meta.save(&paths.meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("korterm-store-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("home").join(".ssh")).unwrap();
            Sandbox(dir)
        }

        fn paths(&self) -> Paths {
            Paths::new(&self.0.join("cfg"), &self.0.join("home"))
        }

        fn write_ssh(&self, text: &str) {
            fs::write(self.paths().ssh_config, text).unwrap();
        }

        fn ssh(&self) -> String {
            fs::read_to_string(self.paths().ssh_config).unwrap()
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn host(name: &str, address: &str) -> Host {
        Host {
            name: name.into(),
            host: address.into(),
            ..Host::default()
        }
    }

    #[test]
    fn inventory_lists_hosts_with_their_groups() {
        let sb = Sandbox::new("inv");
        sb.write_ssh("Host a\n    HostName a.lan\nHost b c\n    User u\n");
        update_meta(&sb.paths(), |m| {
            m.set_group("a", Some("prod"));
            Ok(())
        })
        .unwrap();
        let inv = Inventory::load(&sb.paths()).unwrap();
        let names: Vec<_> = inv.entries.iter().map(|e| e.host.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(inv.find("a").unwrap().host.group.as_deref(), Some("prod"));
        assert!(inv.find("a").unwrap().editable);
        assert!(!inv.find("b").unwrap().editable);
    }

    #[test]
    fn a_missing_ssh_config_is_an_empty_list() {
        let sb = Sandbox::new("empty");
        assert!(Inventory::load(&sb.paths()).unwrap().entries.is_empty());
    }

    #[test]
    fn save_creates_edits_renames_and_deletes() {
        let sb = Sandbox::new("ops");
        let paths = sb.paths();
        let new = Host {
            group: Some("prod".into()),
            user: Some("me".into()),
            ..host("web", "10.0.0.5")
        };
        save_host(&paths, None, &new).unwrap();
        assert!(sb
            .ssh()
            .contains("Host web\n    HostName 10.0.0.5\n    User me\n"));
        assert!(save_host(&paths, None, &new).is_err(), "duplicate");

        let renamed = Host {
            name: "front".into(),
            port: Some(2200),
            ..new.clone()
        };
        save_host(&paths, Some("web"), &renamed).unwrap();
        let ssh = sb.ssh();
        assert!(ssh.contains("Host front\n") && !ssh.contains("Host web"));
        assert!(ssh.contains("    Port 2200\n"));
        let inv = Inventory::load(&paths).unwrap();
        assert_eq!(
            inv.find("front").unwrap().host.group.as_deref(),
            Some("prod")
        );

        delete_host(&paths, "front").unwrap();
        assert!(!sb.ssh().contains("front"));
        let inv = Inventory::load(&paths).unwrap();
        assert!(inv.entries.is_empty());
        assert!(
            inv.meta.group("prod").is_some(),
            "the group outlives its hosts"
        );
    }

    #[test]
    fn reorder_host_moves_its_block_in_the_ssh_config() {
        let sb = Sandbox::new("reorder");
        let paths = sb.paths();
        for name in ["a", "b", "c"] {
            save_host(&paths, None, &host(name, name)).unwrap();
        }
        let order = |inv: &Inventory| -> Vec<String> {
            inv.entries.iter().map(|e| e.host.name.clone()).collect()
        };
        assert_eq!(order(&Inventory::load(&paths).unwrap()), ["a", "b", "c"]);

        reorder_host(&paths, "c", "a", false).unwrap();
        assert_eq!(order(&Inventory::load(&paths).unwrap()), ["c", "a", "b"]);

        assert!(reorder_host(&paths, "nope", "a", false).is_err());
    }

    #[test]
    fn reorder_and_regroup_moves_and_joins_the_group() {
        let sb = Sandbox::new("regroup");
        let paths = sb.paths();
        save_host(
            &paths,
            None,
            &Host {
                group: Some("prod".into()),
                ..host("a", "a")
            },
        )
        .unwrap();
        save_host(&paths, None, &host("b", "b")).unwrap();

        reorder_and_regroup(&paths, "b", "a", false, Some("prod")).unwrap();
        let inv = Inventory::load(&paths).unwrap();
        assert_eq!(
            inv.entries
                .iter()
                .map(|e| e.host.name.clone())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(inv.find("b").unwrap().host.group.as_deref(), Some("prod"));
    }

    #[test]
    fn reorder_and_regroup_puts_the_ssh_config_back_if_the_group_write_fails() {
        let sb = Sandbox::new("regroup-rollback");
        let paths = sb.paths();
        save_host(&paths, None, &host("a", "a")).unwrap();
        save_host(&paths, None, &host("b", "b")).unwrap();
        let before = sb.ssh();

        // A directory where hosts.yaml should be makes saving it fail.
        fs::create_dir_all(&paths.meta).unwrap();

        assert!(reorder_and_regroup(&paths, "b", "a", false, Some("prod")).is_err());
        assert_eq!(sb.ssh(), before, "the SSH config was put back unchanged");
    }

    #[test]
    fn unsafe_hosts_are_not_written() {
        let sb = Sandbox::new("unsafe");
        let paths = sb.paths();
        assert!(save_host(&paths, None, &host("a b", "h")).is_err());
        assert!(save_host(&paths, None, &host("a", "-oProxyCommand=x")).is_err());
        assert!(!paths.ssh_config.exists());
    }

    #[test]
    fn migration_is_planned_first_and_changes_nothing_until_applied() {
        let sb = Sandbox::new("migrate");
        let paths = sb.paths();
        sb.write_ssh("Host a\n    HostName a.lan\n");
        fs::create_dir_all(paths.meta.parent().unwrap()).unwrap();
        let legacy = "hosts:\n- {name: a, group: prod, host: a.lan}\n- {name: b, host: b.lan, user: u}\n- {name: 'bad name', host: c.lan}\n";
        fs::write(&paths.meta, legacy).unwrap();

        let plan = pending_migration(&paths).unwrap().unwrap();
        assert_eq!(plan.add.len(), 1);
        assert_eq!(plan.add[0].name, "b");
        assert_eq!(plan.skipped, ["bad name"]);
        assert_eq!(fs::read_to_string(&paths.meta).unwrap(), legacy);
        assert!(!sb.ssh().contains("Host b"));

        // Until it is accepted, a change of groups is refused rather than losing host b.
        assert!(update_meta(&paths, |m| {
            m.add_group("x");
            Ok(())
        })
        .is_err());
        assert_eq!(fs::read_to_string(&paths.meta).unwrap(), legacy);

        assert_eq!(apply_migration(&paths).unwrap(), 1);
        assert!(sb
            .ssh()
            .contains("Host b\n    HostName b.lan\n    User u\n"));
        assert_eq!(
            fs::read_to_string(paths.meta.with_extension("yaml.bak")).unwrap(),
            legacy
        );
        let inv = Inventory::load(&paths).unwrap();
        assert_eq!(inv.find("a").unwrap().host.group.as_deref(), Some("prod"));
        assert!(pending_migration(&paths).unwrap().is_none());
        assert_eq!(apply_migration(&paths).unwrap(), 0, "nothing left to do");
    }

    #[test]
    fn a_legacy_file_with_nothing_to_add_is_converted_by_the_first_change() {
        let sb = Sandbox::new("convert");
        let paths = sb.paths();
        sb.write_ssh("Host a\n    HostName a.lan\n");
        fs::create_dir_all(paths.meta.parent().unwrap()).unwrap();
        fs::write(
            &paths.meta,
            "hosts:\n- {name: a, group: prod, host: a.lan}\n",
        )
        .unwrap();
        update_meta(&paths, |m| {
            m.set_collapsed("prod", true);
            Ok(())
        })
        .unwrap();
        let text = fs::read_to_string(&paths.meta).unwrap();
        assert!(
            text.contains("collapsed: true") && !text.contains("host: a.lan"),
            "{text}"
        );
    }

    #[test]
    fn a_failed_meta_write_puts_the_ssh_config_back() {
        let sb = Sandbox::new("rollback");
        let paths = sb.paths();
        let original = "Host a\n    HostName a.lan\n";
        sb.write_ssh(original);
        // A directory where hosts.yaml should be makes saving it fail.
        fs::create_dir_all(&paths.meta).unwrap();
        let h = Host {
            group: Some("g".into()),
            ..host("b", "b.lan")
        };
        assert!(save_host(&paths, None, &h).is_err());
        assert_eq!(sb.ssh(), original);
    }

    #[test]
    fn a_failed_meta_delete_puts_the_ssh_config_back() {
        let sb = Sandbox::new("delete-rollback");
        let paths = sb.paths();
        let original = "Host a\n    HostName a.lan\nHost b\n    HostName b.lan\n";
        sb.write_ssh(original);
        // A directory where hosts.yaml should be makes loading/updating metadata fail after the
        // SSH block was tentatively removed.
        fs::create_dir_all(&paths.meta).unwrap();
        assert!(delete_host(&paths, "a").is_err());
        assert_eq!(sb.ssh(), original);
    }

    #[test]
    fn a_broken_hosts_yaml_does_not_hide_the_hosts() {
        let sb = Sandbox::new("broken");
        let paths = sb.paths();
        sb.write_ssh("Host a\n    HostName a.lan\n");
        fs::create_dir_all(paths.meta.parent().unwrap()).unwrap();
        fs::write(&paths.meta, "groups: [oops").unwrap();
        let inv = Inventory::load(&paths).unwrap();
        assert_eq!(inv.entries.len(), 1);
        assert_eq!(inv.notes.len(), 1);
    }

    #[test]
    fn a_change_that_changes_nothing_writes_nothing() {
        let sb = Sandbox::new("noop");
        let paths = sb.paths();
        update_meta(&paths, |_| Ok(())).unwrap();
        assert!(!paths.meta.exists());
    }
}
