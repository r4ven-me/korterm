//! What the SSH config cannot hold: which group a host is listed under, the groups' colours
//! and whether a group is collapsed. Stored in `hosts.yaml`. The hosts themselves live in
//! `~/.ssh/config`.
//!
//! The first version of `hosts.yaml` was a full host list (`hosts:` as a sequence). Such a file
//! still loads: its groups are kept and its hosts are returned in [`Loaded::legacy`] so they can
//! be moved into the SSH config.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{write_private, Error, Host};

/// Colours given to groups that have none of their own, in the Nord palette the rest of the
/// window uses.
pub const AUTO_COLORS: [&str; 8] = [
    "#bf616a", "#d08770", "#ebcb8b", "#a3be8c", "#8fbcbb", "#88c0d0", "#81a1c1", "#b48ead",
];

/// How narrow and how wide the host panel may be, in pixels.
pub const PANEL_WIDTH_MIN: u32 = 200;
pub const PANEL_WIDTH_MAX: u32 = 900;

fn auto_index(group: &str) -> usize {
    // FNV-1a, so the choice does not depend on the standard library's hasher.
    let mut hash: u32 = 0x811c_9dc5;
    for byte in group.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash as usize % AUTO_COLORS.len()
}

/// The colour a group without one starts from: the same name always gets the same colour.
/// [`Meta::color_of`] moves on when an earlier group already has it.
pub fn auto_color(group: &str) -> &'static str {
    AUTO_COLORS[auto_index(group)]
}

/// The red, green and blue of `#rrggbb`.
pub fn parse_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Group {
    pub name: String,
    /// `#rrggbb`; none means the automatic colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Tabler identifier; none means the default folder icon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub collapsed: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Where the password of a host is kept. The password itself is never in `hosts.yaml`; this only
/// says whether there is one, so a connection looks for it (and may ask for the keyring to be
/// unlocked) only when there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PasswordWhere {
    /// The system keyring (Secret Service).
    Keyring,
}

/// A key passphrase is kept only in Secret Service and is bound to this exact identity path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IdentityPassphraseWhere {
    Keyring,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct IdentityPassphrase {
    pub identity_file: PathBuf,
    pub kept: IdentityPassphraseWhere,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HostMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<PasswordWhere>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(
        rename = "identity-passphrase",
        skip_serializing_if = "Option::is_none"
    )]
    pub identity_passphrase: Option<IdentityPassphrase>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Meta {
    /// In the order they are shown.
    pub groups: Vec<Group>,
    pub hosts: BTreeMap<String, HostMeta>,
    /// Width of the host panel, in pixels, as the user last dragged it.
    #[serde(rename = "panel-width", skip_serializing_if = "Option::is_none")]
    pub panel_width: Option<u32>,
}

/// The two shapes `hosts:` can have in the file.
#[derive(Deserialize)]
#[serde(untagged)]
enum HostsField {
    Map(BTreeMap<String, HostMeta>),
    List(Vec<Host>),
}

impl Default for HostsField {
    fn default() -> Self {
        HostsField::Map(BTreeMap::new())
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Raw {
    groups: Vec<Group>,
    hosts: HostsField,
    #[serde(rename = "panel-width")]
    panel_width: Option<u32>,
}

/// A parsed `hosts.yaml`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    pub meta: Meta,
    /// Hosts of a first-version file, whose fields now belong in the SSH config.
    pub legacy: Vec<Host>,
}

impl Meta {
    pub fn parse(text: &str) -> Result<Loaded, Error> {
        let raw: Raw = serde_yaml_ng::from_str(text).map_err(|e| Error::Parse(e.to_string()))?;
        let mut meta = Meta {
            groups: raw.groups,
            hosts: BTreeMap::new(),
            panel_width: raw.panel_width,
        };
        let mut legacy = Vec::new();
        match raw.hosts {
            HostsField::Map(map) => meta.hosts = map,
            HostsField::List(list) => {
                for host in list {
                    host.validate()?;
                    if let Some(group) = &host.group {
                        meta.hosts.insert(
                            host.name.clone(),
                            HostMeta {
                                group: Some(group.clone()),
                                password: None,
                                icon: None,
                                identity_passphrase: None,
                            },
                        );
                    }
                    legacy.push(host);
                }
            }
        }
        meta.normalize();
        meta.validate()?;
        Ok(Loaded { meta, legacy })
    }

    /// A missing file is an empty `Meta`.
    pub fn load(path: &Path) -> Result<Loaded, Error> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Loaded::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        self.validate()?;
        let text = serde_yaml_ng::to_string(self).map_err(|e| Error::Parse(e.to_string()))?;
        write_private(path, &text)
    }

    /// Makes every group a host refers to exist, and drops hosts with no metadata.
    fn normalize(&mut self) {
        // A width from a hand-edited file must not make the panel unusable.
        self.panel_width = self
            .panel_width
            .map(|w| w.clamp(PANEL_WIDTH_MIN, PANEL_WIDTH_MAX));
        self.hosts.retain(|_, m| {
            m.group.is_some()
                || m.password.is_some()
                || m.icon.is_some()
                || m.identity_passphrase.is_some()
        });
        let missing: Vec<String> = self
            .hosts
            .values()
            .filter_map(|m| m.group.clone())
            .filter(|g| !self.groups.iter().any(|x| &x.name == g))
            .collect();
        for name in missing {
            if !self.groups.iter().any(|x| x.name == name) {
                self.groups.push(Group {
                    name,
                    ..Group::default()
                });
            }
        }
    }

    pub fn validate(&self) -> Result<(), Error> {
        for (i, group) in self.groups.iter().enumerate() {
            crate::check_label("group", &group.name)?;
            if let Some(color) = &group.color {
                if parse_color(color).is_none() {
                    return Err(Error::Invalid(format!(
                        "group '{}': colour '{color}' is not #rrggbb",
                        group.name
                    )));
                }
            }
            if self.groups[..i].iter().any(|g| g.name == group.name) {
                return Err(Error::Invalid(format!("duplicate group '{}'", group.name)));
            }
        }
        Ok(())
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.name == name)
    }

    /// The group a host is listed under.
    pub fn group_of(&self, host: &str) -> Option<&str> {
        self.hosts.get(host).and_then(|m| m.group.as_deref())
    }

    /// The colour a group is drawn with: its own, or an automatic one. Automatic colours start
    /// from the group's name and skip colours that groups before it already have, so neighbours
    /// differ while there are colours left.
    pub fn color_of(&self, group: &str) -> String {
        // Colours somebody picked are never handed out, wherever in the list the group is.
        let mut used: Vec<String> = self.groups.iter().filter_map(|g| g.color.clone()).collect();
        for g in &self.groups {
            let color = match &g.color {
                Some(color) => color.clone(),
                None => {
                    let start = auto_index(&g.name);
                    (0..AUTO_COLORS.len())
                        .map(|i| AUTO_COLORS[(start + i) % AUTO_COLORS.len()])
                        .find(|c| !used.iter().any(|u| u.eq_ignore_ascii_case(c)))
                        .unwrap_or(AUTO_COLORS[start])
                        .to_string()
                }
            };
            if g.name == group {
                return color;
            }
            if g.color.is_none() {
                used.push(color);
            }
        }
        auto_color(group).to_string()
    }

    /// Creates the group if it is new. Returns false when it already existed.
    pub fn add_group(&mut self, name: &str) -> bool {
        if self.group(name).is_some() {
            return false;
        }
        self.groups.push(Group {
            name: name.to_string(),
            ..Group::default()
        });
        true
    }

    /// Lists a host under `group` (created when new), or at the top level for `None`.
    pub fn set_group(&mut self, host: &str, group: Option<&str>) {
        if let Some(group) = group {
            self.add_group(group);
        }
        self.host_entry(host).group = group.map(str::to_string);
        self.drop_empty(host);
    }

    /// Where the host's password is kept, or `None` when it has none.
    pub fn password_of(&self, host: &str) -> Option<PasswordWhere> {
        self.hosts.get(host).and_then(|m| m.password)
    }

    pub fn set_password(&mut self, host: &str, kept: Option<PasswordWhere>) {
        self.host_entry(host).password = kept;
        self.drop_empty(host);
    }

    /// The keyring passphrase binding for this host, if one is configured.
    pub fn identity_passphrase_of(&self, host: &str) -> Option<&IdentityPassphrase> {
        self.hosts
            .get(host)
            .and_then(|meta| meta.identity_passphrase.as_ref())
    }

    pub fn set_identity_passphrase(&mut self, host: &str, binding: Option<IdentityPassphrase>) {
        self.host_entry(host).identity_passphrase = binding;
        self.drop_empty(host);
    }

    /// The host's icon name, or `None` when it uses the default icon.
    pub fn icon_of(&self, host: &str) -> Option<&str> {
        self.hosts.get(host).and_then(|m| m.icon.as_deref())
    }

    pub fn set_icon(&mut self, host: &str, icon: Option<&str>) {
        self.host_entry(host).icon = icon.map(str::to_string);
        self.drop_empty(host);
    }

    fn host_entry(&mut self, host: &str) -> &mut HostMeta {
        self.hosts.entry(host.to_string()).or_default()
    }

    /// A host with no group, credential location, or icon has nothing to remember.
    fn drop_empty(&mut self, host: &str) {
        if self.hosts.get(host).is_some_and(|m| {
            m.group.is_none()
                && m.password.is_none()
                && m.icon.is_none()
                && m.identity_passphrase.is_none()
        }) {
            self.hosts.remove(host);
        }
    }

    pub fn rename_group(&mut self, old: &str, new: &str) -> Result<(), Error> {
        if old == new {
            return Ok(());
        }
        crate::check_label("group", new)?;
        if self.group(new).is_some() {
            return Err(Error::Invalid(format!("group '{new}' already exists")));
        }
        let Some(group) = self.groups.iter_mut().find(|g| g.name == old) else {
            return Err(Error::Invalid(format!("no group '{old}'")));
        };
        group.name = new.to_string();
        for meta in self.hosts.values_mut() {
            if meta.group.as_deref() == Some(old) {
                meta.group = Some(new.to_string());
            }
        }
        Ok(())
    }

    /// Removes a group; its hosts move to the top level.
    pub fn remove_group(&mut self, name: &str) {
        self.groups.retain(|g| g.name != name);
        for meta in self.hosts.values_mut() {
            if meta.group.as_deref() == Some(name) {
                meta.group = None;
            }
        }
        self.hosts.retain(|_, m| {
            m.group.is_some()
                || m.password.is_some()
                || m.icon.is_some()
                || m.identity_passphrase.is_some()
        });
    }

    pub fn set_color(&mut self, group: &str, color: Option<&str>) -> Result<(), Error> {
        if let Some(color) = color {
            if parse_color(color).is_none() {
                return Err(Error::Invalid(format!("colour '{color}' is not #rrggbb")));
            }
        }
        let Some(group) = self.groups.iter_mut().find(|g| g.name == group) else {
            return Err(Error::Invalid(format!("no group '{group}'")));
        };
        group.color = color.map(str::to_string);
        Ok(())
    }

    pub fn set_collapsed(&mut self, group: &str, collapsed: bool) {
        if let Some(group) = self.groups.iter_mut().find(|g| g.name == group) {
            group.collapsed = collapsed;
        }
    }

    /// Sets an existing group's icon without creating a missing group.
    pub fn set_group_icon(&mut self, group: &str, icon: Option<&str>) -> Result<(), Error> {
        let Some(group) = self.groups.iter_mut().find(|g| g.name == group) else {
            return Err(Error::Invalid(format!("no group '{group}'")));
        };
        group.icon = icon.map(str::to_string);
        Ok(())
    }

    /// Moves group `name` next to group `target`: just before it, or just after when `after` is
    /// true. Does nothing when either group is missing, or they are the same group.
    pub fn reorder_group(&mut self, name: &str, target: &str, after: bool) {
        korterm_core::lists::reorder_by_name(&mut self.groups, name, target, after, |g| &g.name);
    }

    pub fn rename_host(&mut self, old: &str, new: &str) {
        if let Some(meta) = self.hosts.remove(old) {
            self.hosts.insert(new.to_string(), meta);
        }
    }

    pub fn remove_host(&mut self, name: &str) {
        self.hosts.remove(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_color_is_stable_and_from_the_palette() {
        assert_eq!(auto_color("prod"), auto_color("prod"));
        assert!(AUTO_COLORS.contains(&auto_color("anything")));
        assert!(AUTO_COLORS.iter().all(|c| parse_color(c).is_some()));
    }

    #[test]
    fn colours_are_checked() {
        assert_eq!(parse_color("#88c0d0"), Some([0x88, 0xc0, 0xd0]));
        for bad in ["88c0d0", "#88c0d", "#88c0d0f", "#gggggg", "#88c0dé", ""] {
            assert_eq!(parse_color(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn round_trip_keeps_order_and_colours() {
        let mut meta = Meta::default();
        meta.set_group("web", Some("prod"));
        meta.set_group("db", Some("prod"));
        meta.set_group("lab", Some("dev"));
        meta.set_color("prod", Some("#bf616a")).unwrap();
        meta.set_collapsed("dev", true);
        let text = serde_yaml_ng::to_string(&meta).unwrap();
        let loaded = Meta::parse(&text).unwrap();
        assert_eq!(loaded.meta, meta);
        assert!(loaded.legacy.is_empty());
        assert_eq!(meta.groups[0].name, "prod");
        assert_eq!(meta.color_of("prod"), "#bf616a");
        assert_eq!(meta.color_of("dev"), auto_color("dev"));
    }

    #[test]
    fn automatic_colours_differ_between_groups() {
        let mut meta = Meta::default();
        for i in 0..8 {
            meta.add_group(&format!("group {i}"));
        }
        let mut colors: Vec<String> = meta.groups.iter().map(|g| meta.color_of(&g.name)).collect();
        colors.sort();
        colors.dedup();
        assert_eq!(colors.len(), 8, "eight groups, eight colours");
        // An explicit colour is not handed out again, before it or after it.
        meta.set_color("group 5", Some(AUTO_COLORS[3])).unwrap();
        for name in ["group 0", "group 1", "group 7"] {
            assert_ne!(meta.color_of(name), AUTO_COLORS[3], "{name}");
        }
    }

    #[test]
    fn panel_width_is_kept_and_kept_within_bounds() {
        let loaded = Meta::parse("panel-width: 350\n").unwrap();
        assert_eq!(loaded.meta.panel_width, Some(350));
        let text = serde_yaml_ng::to_string(&loaded.meta).unwrap();
        assert!(text.contains("panel-width: 350"), "{text}");
        assert_eq!(
            Meta::parse("panel-width: 5\n").unwrap().meta.panel_width,
            Some(PANEL_WIDTH_MIN)
        );
        assert_eq!(
            Meta::parse("panel-width: 99999\n")
                .unwrap()
                .meta
                .panel_width,
            Some(PANEL_WIDTH_MAX)
        );
        assert!(!serde_yaml_ng::to_string(&Meta::default())
            .unwrap()
            .contains("panel-width"));
    }

    #[test]
    fn where_a_password_is_kept_is_remembered_apart_from_the_group() {
        let mut meta = Meta::default();
        meta.set_group("web", Some("prod"));
        meta.set_password("web", Some(PasswordWhere::Keyring));
        meta.set_group("web", None);
        assert_eq!(
            meta.password_of("web"),
            Some(PasswordWhere::Keyring),
            "the group went, not this"
        );
        let text = serde_yaml_ng::to_string(&meta).unwrap();
        assert!(text.contains("password: keyring"), "{text}");
        assert!(!text.contains("hunter"), "never a password itself");
        let loaded = Meta::parse(&text).unwrap().meta;
        assert_eq!(loaded.password_of("db"), None);
        meta.rename_host("web", "front");
        assert_eq!(meta.password_of("front"), Some(PasswordWhere::Keyring));
        meta.set_password("front", None);
        assert!(
            !meta.hosts.contains_key("front"),
            "nothing left to remember"
        );
        assert!(Meta::parse("hosts:\n  a: {password: plain}\n").is_err());
    }

    #[test]
    fn identity_passphrase_binding_round_trips_without_a_secret() {
        let loaded = Meta::parse(
            "hosts:\n  web:\n    identity-passphrase:\n      identity-file: /home/me/.ssh/id_ed25519\n      kept: keyring\n",
        )
        .unwrap();
        let binding = loaded.meta.identity_passphrase_of("web").unwrap();
        assert_eq!(
            binding.identity_file,
            PathBuf::from("/home/me/.ssh/id_ed25519")
        );
        assert_eq!(binding.kept, IdentityPassphraseWhere::Keyring);
        let yaml = serde_yaml_ng::to_string(&loaded.meta).unwrap();
        assert!(yaml.contains("identity-passphrase:"));
        assert!(!yaml.contains("secret"));
        assert_eq!(Meta::parse(&yaml).unwrap().meta, loaded.meta);
    }

    #[test]
    fn identity_binding_survives_group_removal_and_follows_host_rename() {
        let mut meta = Meta::default();
        meta.set_group("web", Some("prod"));
        meta.set_identity_passphrase(
            "web",
            Some(IdentityPassphrase {
                identity_file: PathBuf::from("/key"),
                kept: IdentityPassphraseWhere::Keyring,
            }),
        );
        meta.remove_group("prod");
        assert!(meta.identity_passphrase_of("web").is_some());
        meta.rename_host("web", "api");
        assert!(meta.identity_passphrase_of("web").is_none());
        assert!(meta.identity_passphrase_of("api").is_some());
        meta.set_identity_passphrase("api", None);
        assert!(!meta.hosts.contains_key("api"));
    }

    #[test]
    fn old_host_metadata_without_an_icon_still_loads() {
        let loaded = Meta::parse("hosts:\n  web: {group: prod, password: keyring}\n").unwrap();
        assert_eq!(loaded.meta.group_of("web"), Some("prod"));
        assert_eq!(loaded.meta.password_of("web"), Some(PasswordWhere::Keyring));
        assert_eq!(loaded.meta.icon_of("web"), None);
        let text = serde_yaml_ng::to_string(&loaded.meta).unwrap();
        assert!(!text.contains("icon:"), "{text}");
    }

    #[test]
    fn old_group_metadata_without_an_icon_still_loads() {
        for hosts in ["hosts: {}\n", "hosts: []\n"] {
            let loaded = Meta::parse(&format!(
                "groups:\n  - {{name: prod, color: '#88c0d0', collapsed: true}}\n{hosts}"
            ))
            .unwrap();
            assert_eq!(loaded.meta.group("prod").unwrap().icon, None);
            assert!(!serde_yaml_ng::to_string(&loaded.meta)
                .unwrap()
                .contains("icon:"));
        }
    }

    #[test]
    fn group_icon_round_trip_and_reset() {
        let mut meta = Meta::default();
        meta.add_group("prod");
        meta.set_group_icon("prod", Some("server")).unwrap();
        let text = serde_yaml_ng::to_string(&meta).unwrap();
        assert_eq!(Meta::parse(&text).unwrap().meta, meta);
        meta.set_group_icon("prod", None).unwrap();
        assert_eq!(meta.group("prod").unwrap().icon, None);
        let text = serde_yaml_ng::to_string(&meta).unwrap();
        assert!(!text.contains("icon:"));
        assert_eq!(Meta::parse(&text).unwrap().meta, meta);
    }

    #[test]
    fn group_icon_survives_rename_and_other_group_removal() {
        let mut meta = Meta::default();
        meta.set_group("web", Some("prod"));
        meta.add_group("dev");
        meta.set_group_icon("prod", Some("database")).unwrap();
        meta.set_icon("web", Some("server"));
        meta.rename_group("prod", "production").unwrap();
        meta.set_color("production", Some("#88c0d0")).unwrap();
        meta.set_collapsed("production", true);
        meta.remove_group("dev");
        assert_eq!(
            meta.group("production").unwrap().icon.as_deref(),
            Some("database")
        );
        let text = serde_yaml_ng::to_string(&meta).unwrap();
        assert_eq!(Meta::parse(&text).unwrap().meta, meta);
        meta.remove_group("production");
        assert_eq!(meta.group_of("web"), None);
        assert_eq!(meta.icon_of("web"), Some("server"));
    }

    #[test]
    fn unknown_group_icon_identifiers_persist() {
        let mut meta = Meta::default();
        meta.add_group("prod");
        meta.set_group_icon("prod", Some("future-tabler-icon"))
            .unwrap();
        let text = serde_yaml_ng::to_string(&meta).unwrap();
        assert_eq!(Meta::parse(&text).unwrap().meta, meta);
    }

    #[test]
    fn setting_a_missing_group_icon_does_not_create_a_group() {
        let mut meta = Meta::default();
        for icon in [Some("server"), None] {
            assert!(meta.set_group_icon("missing", icon).is_err());
            assert_eq!(meta, Meta::default());
        }
    }

    #[test]
    fn icon_round_trip_preserves_icon_only_hosts() {
        let loaded = Meta::parse("hosts:\n  web: {icon: server}\n").unwrap();
        assert_eq!(loaded.meta.icon_of("web"), Some("server"));
        assert_eq!(loaded.meta.group_of("web"), None);

        let text = serde_yaml_ng::to_string(&loaded.meta).unwrap();
        assert!(text.contains("icon: server"), "{text}");
        assert_eq!(Meta::parse(&text).unwrap().meta, loaded.meta);
    }

    #[test]
    fn icon_updates_drop_rename_and_remove_host_metadata() {
        let mut meta = Meta::default();
        meta.set_icon("web", Some("server"));
        meta.set_group("web", Some("prod"));
        meta.remove_group("prod");
        assert_eq!(meta.group_of("web"), None);
        assert_eq!(meta.icon_of("web"), Some("server"));

        meta.rename_host("web", "front");
        assert_eq!(meta.icon_of("web"), None);
        assert_eq!(meta.icon_of("front"), Some("server"));

        meta.remove_host("front");
        assert_eq!(meta.icon_of("front"), None);

        meta.set_icon("db", Some("database"));
        meta.set_icon("db", None);
        assert!(!meta.hosts.contains_key("db"));
    }

    #[test]
    fn a_group_a_host_names_exists() {
        let loaded = Meta::parse("hosts:\n  web: {group: prod}\n").unwrap();
        assert!(loaded.meta.group("prod").is_some());
    }

    #[test]
    fn legacy_file_keeps_groups_and_returns_hosts() {
        let text =
            "hosts:\n- name: web\n  group: prod\n  host: 10.0.0.5\n- name: box\n  host: box.lan\n";
        let loaded = Meta::parse(text).unwrap();
        assert_eq!(loaded.legacy.len(), 2);
        assert_eq!(loaded.meta.group_of("web"), Some("prod"));
        assert_eq!(loaded.meta.group_of("box"), None);
        assert_eq!(loaded.meta.groups.len(), 1);
    }

    #[test]
    fn bad_input_is_rejected() {
        assert!(Meta::parse("groups:\n  - {name: a, color: red}\n").is_err());
        assert!(Meta::parse("groups:\n  - {name: a}\n  - {name: a}\n").is_err());
        assert!(Meta::parse("groups:\n  - {name: a, shade: dark}\n").is_err());
        assert!(Meta::parse("hosts:\n  web: {group: prod, color: x}\n").is_err());
    }

    #[test]
    fn group_operations() {
        let mut meta = Meta::default();
        meta.set_group("a", Some("g1"));
        meta.set_group("b", Some("g1"));
        meta.rename_group("g1", "g2").unwrap();
        assert_eq!(meta.group_of("a"), Some("g2"));
        assert!(meta.rename_group("g2", "g2").is_ok());
        meta.add_group("g3");
        assert!(meta.rename_group("g2", "g3").is_err());
        meta.rename_host("a", "c");
        assert_eq!(meta.group_of("c"), Some("g2"));
        assert_eq!(meta.group_of("a"), None);
        meta.remove_group("g2");
        assert_eq!(meta.group_of("b"), None);
        assert!(meta.group("g2").is_none());
        assert!(meta.group("g3").is_some());
    }

    #[test]
    fn groups_reorder_next_to_another_group() {
        let mut meta = Meta::default();
        for name in ["a", "b", "c"] {
            meta.add_group(name);
        }
        fn names(meta: &Meta) -> Vec<&str> {
            meta.groups.iter().map(|g| g.name.as_str()).collect()
        }
        assert_eq!(names(&meta), ["a", "b", "c"]);

        meta.reorder_group("c", "a", false);
        assert_eq!(names(&meta), ["c", "a", "b"]);

        meta.reorder_group("c", "a", true);
        assert_eq!(names(&meta), ["a", "c", "b"]);
    }

    #[test]
    fn reordering_a_group_next_to_itself_or_a_missing_one_does_nothing() {
        let mut meta = Meta::default();
        for name in ["a", "b"] {
            meta.add_group(name);
        }
        meta.reorder_group("a", "a", false);
        assert_eq!(meta.groups[0].name, "a");
        meta.reorder_group("a", "nope", false);
        assert_eq!(meta.groups[0].name, "a");
        meta.reorder_group("nope", "b", false);
        assert_eq!(meta.groups.len(), 2);
    }

    #[test]
    fn save_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("korterm-meta-{}", std::process::id()));
        let path = dir.join("hosts.yaml");
        let mut meta = Meta::default();
        meta.set_group("a", Some("g"));
        meta.set_group_icon("g", Some("folder")).unwrap();
        meta.save(&path).unwrap();
        assert_eq!(Meta::load(&path).unwrap().meta, meta);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
