//! Global configuration profiles stored under `$XDG_CONFIG_HOME/korterm/`.
//!
//! `Default` maps to `config.yaml`. Named profiles live in `profiles/<Name>.yaml`.
//! When `--profile` is omitted at startup, `active-profile` selects which profile opens.

use std::fs;
use std::path::{Path, PathBuf};

use crate::i18n::{is_russian, text};
use crate::settings::{Settings, SettingsError};

pub const DEFAULT_PROFILE: &str = "Default";
pub const STARTUP_PROFILE_FILE: &str = "active-profile";
pub const PROFILES_DIR: &str = "profiles";
const MAX_PROFILE_NAME_CHARS: usize = 64;
const MAX_STARTUP_PROFILE_BYTES: u64 = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileTarget {
    Named(String),
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveProfile {
    pub target: ProfileTarget,
    pub path: Option<PathBuf>,
    pub explicit_cli: bool,
}

impl ActiveProfile {
    pub fn display_name(&self) -> String {
        match &self.target {
            ProfileTarget::Named(name) => name.clone(),
            ProfileTarget::File(path) => path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map_or_else(|| path.display().to_string(), str::to_string),
        }
    }

    pub fn named(&self) -> Option<&str> {
        match &self.target {
            ProfileTarget::Named(name) => Some(name.as_str()),
            ProfileTarget::File(_) => None,
        }
    }
}

/// Validates a profile name so it is safe to store as `<name>.yaml` inside `profiles/`.
pub fn validate_profile_name(raw: &str, allow_default: bool) -> Result<String, SettingsError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(SettingsError::Invalid(
            text(
                "profile name must not be empty",
                "имя профиля не должно быть пустым",
            )
            .into(),
        ));
    }
    if name.chars().count() > MAX_PROFILE_NAME_CHARS {
        return Err(SettingsError::Invalid(if is_russian() {
            format!("имя профиля не должно быть длиннее {MAX_PROFILE_NAME_CHARS} символов")
        } else {
            format!("profile name must be at most {MAX_PROFILE_NAME_CHARS} characters")
        }));
    }
    if name == "."
        || name == ".."
        || name.starts_with('.')
        || name.starts_with('-')
        || name.contains(['/', '\\', '\0', ':'])
        || name.chars().any(char::is_control)
    {
        return Err(SettingsError::Invalid(if is_russian() {
            format!("недопустимое имя профиля {name:?}")
        } else {
            format!("invalid profile name {name:?}")
        }));
    }
    if !allow_default && name.eq_ignore_ascii_case(DEFAULT_PROFILE) {
        return Err(SettingsError::Invalid(
            text(
                "the name \"Default\" is reserved for the main configuration",
                "имя «Default» зарезервировано для основной конфигурации",
            )
            .into(),
        ));
    }
    Ok(name.to_string())
}

/// Parses `--profile <name|path>`. Values containing path separators, starting with `.`, or
/// ending with `.yaml`/`.yml` are treated as filesystem paths; everything else is a profile name.
pub fn parse_cli_target(raw: &str, cwd: Option<&Path>) -> Result<ProfileTarget, SettingsError> {
    if raw.is_empty() || raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(SettingsError::Invalid(
            text(
                "invalid --profile argument",
                "некорректный аргумент --profile",
            )
            .into(),
        ));
    }
    let lower = raw.to_ascii_lowercase();
    let is_path = raw.contains('/')
        || raw.contains('\\')
        || raw.starts_with('.')
        || lower.ends_with(".yaml")
        || lower.ends_with(".yml");
    if is_path {
        let candidate = PathBuf::from(raw);
        let path = if candidate.is_absolute() {
            candidate
        } else if let Some(base) = cwd {
            base.join(candidate)
        } else {
            std::env::current_dir()
                .map_err(SettingsError::Read)?
                .join(candidate)
        };
        return Ok(ProfileTarget::File(path));
    }
    if raw.trim() != raw {
        return Err(SettingsError::Invalid(if is_russian() {
            format!("недопустимое имя профиля {raw:?}")
        } else {
            format!("invalid profile name {raw:?}")
        }));
    }
    let name = validate_profile_name(raw, true)?;
    Ok(ProfileTarget::Named(name))
}

pub fn profiles_dir(config_dir: &Path) -> PathBuf {
    config_dir.join(PROFILES_DIR)
}

pub fn target_path(config_dir: &Path, target: &ProfileTarget) -> PathBuf {
    match target {
        ProfileTarget::Named(name) if name == DEFAULT_PROFILE => config_dir.join("config.yaml"),
        ProfileTarget::Named(name) => profiles_dir(config_dir).join(format!("{name}.yaml")),
        ProfileTarget::File(path) => path.clone(),
    }
}

/// Distinct D-Bus application ID for an explicit `--profile` launch so separate profiles run in
/// independent instances while repeated invocations of the same `--profile` still find each other.
fn lexically_normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn resolve_path_identity(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let normalized = lexically_normalize_path(path);
    if let (Some(parent), Some(name)) = (normalized.parent(), normalized.file_name()) {
        if let Ok(canonical_parent) = fs::canonicalize(parent) {
            return canonical_parent.join(name);
        }
    }
    normalized
}

pub fn application_id(cli_target: Option<&ProfileTarget>) -> String {
    let Some(target) = cli_target else {
        return crate::APP_ID.to_string();
    };
    let key = match target {
        ProfileTarget::Named(name) => format!("named:{name}"),
        ProfileTarget::File(path) => {
            let resolved = resolve_path_identity(path);
            format!("file:{}", resolved.to_string_lossy())
        }
    };
    let h1 = fnv1a_64(key.as_bytes(), 0xcbf29ce484222325);
    let h2 = fnv1a_64(key.as_bytes(), 0x84222325cbf29ce4);
    format!("{}.p_{h1:016x}{h2:016x}", crate::APP_ID)
}

fn fnv1a_64(bytes: &[u8], offset: u64) -> u64 {
    let mut hash = offset;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Lists `"Default"` followed by sorted valid profile names from `profiles/*.yaml`.
pub fn list_profiles(config_dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir(profiles_dir(config_dir)) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") || !path.is_file() {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if validate_profile_name(stem, false).is_ok_and(|valid| valid == stem) {
                names.push(stem.to_string());
            }
        }
    }
    names.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    names.dedup();
    let mut result = Vec::with_capacity(names.len() + 1);
    result.push(DEFAULT_PROFILE.to_string());
    result.extend(names);
    result
}

/// Reads the persisted startup profile name, falling back to `"Default"` if missing or gone.
pub fn startup_profile_name(config_dir: &Path) -> String {
    let pointer = config_dir.join(STARTUP_PROFILE_FILE);
    let Ok(text) = crate::settings::read_bounded_regular_file(&pointer, MAX_STARTUP_PROFILE_BYTES)
    else {
        return DEFAULT_PROFILE.to_string();
    };
    let raw = text.trim();
    if raw.is_empty() || raw == DEFAULT_PROFILE {
        return DEFAULT_PROFILE.to_string();
    }
    if let Ok(name) = validate_profile_name(raw, false) {
        if target_path(config_dir, &ProfileTarget::Named(name.clone())).is_file() {
            return name;
        }
    }
    eprintln!("korterm: startup profile {raw:?} is unavailable, falling back to {DEFAULT_PROFILE}");
    DEFAULT_PROFILE.to_string()
}

pub fn set_startup_profile_name(config_dir: &Path, raw_name: &str) -> Result<(), SettingsError> {
    if raw_name.trim() != raw_name {
        return Err(SettingsError::Invalid(
            text("invalid profile name", "недопустимое имя профиля").into(),
        ));
    }
    let name = validate_profile_name(raw_name, true)?;
    if name != DEFAULT_PROFILE {
        let path = target_path(config_dir, &ProfileTarget::Named(name.clone()));
        if !path.is_file() {
            return Err(SettingsError::Invalid(if is_russian() {
                format!("профиль {name:?} не найден")
            } else {
                format!("profile {name:?} not found")
            }));
        }
    }
    let pointer = config_dir.join(STARTUP_PROFILE_FILE);
    korterm_core::files::write_private(&pointer, &format!("{name}\n")).map_err(SettingsError::Read)
}

pub fn create_profile(
    config_dir: &Path,
    raw_name: &str,
    settings: &Settings,
) -> Result<(String, PathBuf), SettingsError> {
    let name = validate_profile_name(raw_name, false)?;
    let path = target_path(config_dir, &ProfileTarget::Named(name.clone()));
    if path.exists() || fs::symlink_metadata(&path).is_ok() {
        return Err(SettingsError::Invalid(if is_russian() {
            format!("профиль {name:?} уже существует")
        } else {
            format!("profile {name:?} already exists")
        }));
    }
    settings.save(&path)?;
    Ok((name, path))
}

pub fn delete_profile(config_dir: &Path, name: &str) -> Result<(), SettingsError> {
    if name.eq_ignore_ascii_case(DEFAULT_PROFILE) {
        return Err(SettingsError::Invalid(
            text(
                "cannot delete the Default profile",
                "нельзя удалить профиль Default",
            )
            .into(),
        ));
    }
    let name = validate_profile_name(name, false)?;
    let path = target_path(config_dir, &ProfileTarget::Named(name.clone()));
    fs::remove_file(&path).map_err(SettingsError::Read)?;
    let pointer = config_dir.join(STARTUP_PROFILE_FILE);
    if crate::settings::read_bounded_regular_file(&pointer, MAX_STARTUP_PROFILE_BYTES)
        .ok()
        .is_some_and(|saved| saved.trim() == name)
    {
        set_startup_profile_name(config_dir, DEFAULT_PROFILE)?;
    }
    Ok(())
}

pub type LegacyProfiles = Vec<(String, Settings)>;
pub type LoadedTarget = (Option<PathBuf>, Settings, LegacyProfiles);
pub type LoadedStartup = (ActiveProfile, Settings, LegacyProfiles);

pub fn load_target(
    config_dir: Option<&Path>,
    target: &ProfileTarget,
) -> Result<LoadedTarget, SettingsError> {
    match target {
        ProfileTarget::Named(name) if name == DEFAULT_PROFILE => {
            let Some(dir) = config_dir else {
                return Ok((None, Settings::default(), Vec::new()));
            };
            let path = target_path(dir, target);
            let (settings, extra) = Settings::load_with_legacy(&path)?;
            Ok((Some(path), settings, extra))
        }
        ProfileTarget::Named(name) => {
            let dir = config_dir.ok_or_else(|| {
                SettingsError::Invalid(
                    text(
                        "configuration directory is unavailable",
                        "каталог конфигурации недоступен",
                    )
                    .into(),
                )
            })?;
            let path = target_path(dir, target);
            let (settings, extra) =
                Settings::load_existing_with_legacy(&path).map_err(|err| match err {
                    SettingsError::Read(io) if io.kind() == std::io::ErrorKind::NotFound => {
                        SettingsError::Invalid(if is_russian() {
                            format!("профиль {name:?} не найден ({})", path.display())
                        } else {
                            format!("profile {name:?} not found ({})", path.display())
                        })
                    }
                    other => other,
                })?;
            Ok((Some(path), settings, extra))
        }
        ProfileTarget::File(path) => {
            let (settings, extra) = Settings::load_existing_with_legacy(path)?;
            Ok((Some(path.clone()), settings, extra))
        }
    }
}

pub fn load_startup(
    config_dir: Option<&Path>,
    cli_profile: Option<&str>,
    cwd: Option<&Path>,
) -> Result<LoadedStartup, SettingsError> {
    if let Some(raw) = cli_profile {
        let target = parse_cli_target(raw, cwd)?;
        let (path, settings, extra) = load_target(config_dir, &target)?;
        return Ok((
            ActiveProfile {
                target,
                path,
                explicit_cli: true,
            },
            settings,
            extra,
        ));
    }

    let Some(dir) = config_dir else {
        return Ok((
            ActiveProfile {
                target: ProfileTarget::Named(DEFAULT_PROFILE.to_string()),
                path: None,
                explicit_cli: false,
            },
            Settings::default(),
            Vec::new(),
        ));
    };

    let name = startup_profile_name(dir);
    let target = ProfileTarget::Named(name);
    let (path, settings, extra) = load_target(Some(dir), &target)?;
    Ok((
        ActiveProfile {
            target,
            path,
            explicit_cli: false,
        },
        settings,
        extra,
    ))
}

/// Writes migrated extra legacy profiles into `profiles/<Name>.yaml` if they do not exist yet,
/// migrating any legacy `colors:` block on each into `themes` first.
pub fn materialize_legacy_profiles(
    config_dir: &Path,
    extra: Vec<(String, Settings)>,
    themes: &mut Vec<korterm_render::Theme>,
) -> Vec<korterm_render::Theme> {
    let mut written_themes = Vec::new();
    for (raw_name, mut settings) in extra {
        match settings.migrate_legacy_colors(themes) {
            Ok(written) => written_themes.extend(written),
            Err(err) => {
                eprintln!("korterm: cannot migrate colors for profile {raw_name:?}: {err}");
                continue;
            }
        }
        let candidate = if raw_name.trim().eq_ignore_ascii_case(DEFAULT_PROFILE) {
            "Default (legacy)".to_string()
        } else {
            raw_name.clone()
        };
        let Ok(name) = validate_profile_name(&candidate, false) else {
            eprintln!("korterm: skipping legacy profile with unsafe name {raw_name:?}");
            continue;
        };
        let path = target_path(config_dir, &ProfileTarget::Named(name.clone()));
        if path.exists() || fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        if let Err(err) = create_profile(config_dir, &name, &settings) {
            eprintln!("korterm: cannot save migrated profile {name:?}: {err}");
        }
    }
    written_themes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_name_validation_rejects_traversal_and_reserved_default() {
        assert!(validate_profile_name("", true).is_err());
        assert!(validate_profile_name("   ", true).is_err());
        assert!(validate_profile_name(".", true).is_err());
        assert!(validate_profile_name("..", true).is_err());
        assert!(validate_profile_name(".hidden", true).is_err());
        assert!(validate_profile_name("--flag", true).is_err());
        assert!(validate_profile_name("a/b", true).is_err());
        assert!(validate_profile_name("a\\b", true).is_err());
        assert!(validate_profile_name("a:b", true).is_err());
        assert!(validate_profile_name("a\0b", true).is_err());
        assert!(validate_profile_name(&"a".repeat(65), true).is_err());
        assert!(validate_profile_name("Default", false).is_err());
        assert_eq!(validate_profile_name("Default", true).unwrap(), "Default");
        assert_eq!(
            validate_profile_name("  Work-1  ", false).unwrap(),
            "Work-1"
        );
        assert_eq!(validate_profile_name("Работа", false).unwrap(), "Работа");
    }

    #[test]
    fn cli_target_distinguishes_names_from_paths() {
        let cwd = Path::new("/tmp/cwd");
        assert_eq!(
            parse_cli_target("Work", Some(cwd)).unwrap(),
            ProfileTarget::Named("Work".into())
        );
        assert_eq!(
            parse_cli_target("Default", Some(cwd)).unwrap(),
            ProfileTarget::Named("Default".into())
        );
        assert_eq!(
            parse_cli_target("./custom.yaml", Some(cwd)).unwrap(),
            ProfileTarget::File(PathBuf::from("/tmp/cwd/./custom.yaml"))
        );
        assert_eq!(
            parse_cli_target("work.yaml", Some(cwd)).unwrap(),
            ProfileTarget::File(PathBuf::from("/tmp/cwd/work.yaml"))
        );
        assert_eq!(
            parse_cli_target("/etc/korterm/work.yaml", Some(cwd)).unwrap(),
            ProfileTarget::File(PathBuf::from("/etc/korterm/work.yaml"))
        );
        assert!(parse_cli_target("../escape", Some(cwd)).is_ok()); // explicit relative path
        assert!(parse_cli_target("bad/../../name", Some(cwd)).is_ok()); // explicit path
        assert!(parse_cli_target(" Work", Some(cwd)).is_err());
    }

    #[test]
    fn application_id_is_valid_dbus_name_and_distinct_per_target() {
        assert_eq!(application_id(None), "me.r4ven.KorTerm");
        let a = application_id(Some(&ProfileTarget::Named("Work".into())));
        let b = application_id(Some(&ProfileTarget::Named("Test1".into())));
        assert_ne!(a, b);
        assert_ne!(a, "me.r4ven.KorTerm");
        assert!(a.starts_with("me.r4ven.KorTerm.p_"));
        assert!(a
            .split('.')
            .all(|seg| !seg.is_empty() && !seg.as_bytes()[0].is_ascii_digit()));
    }

    #[test]
    fn create_list_switch_and_delete_profiles_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        assert_eq!(list_profiles(root), vec!["Default"]);
        assert_eq!(startup_profile_name(root), "Default");

        let mut work = Settings::default();
        work.font.size = 18.0;
        let (name, path) = create_profile(root, "Work", &work).unwrap();
        assert_eq!(name, "Work");
        assert_eq!(path, root.join("profiles/Work.yaml"));
        assert!(create_profile(root, "Work", &work).is_err());

        assert_eq!(list_profiles(root), vec!["Default", "Work"]);

        set_startup_profile_name(root, "Work").unwrap();
        assert_eq!(startup_profile_name(root), "Work");

        let (active, loaded, _) = load_startup(Some(root), None, None).unwrap();
        assert_eq!(active.target, ProfileTarget::Named("Work".into()));
        assert!(!active.explicit_cli);
        assert_eq!(loaded.font.size, 18.0);

        let (override_profile, _, _) = load_startup(Some(root), Some("Default"), None).unwrap();
        assert!(override_profile.explicit_cli);
        assert_eq!(
            override_profile.target,
            ProfileTarget::Named("Default".into())
        );
        assert_eq!(startup_profile_name(root), "Work");

        delete_profile(root, "Work").unwrap();
        assert_eq!(list_profiles(root), vec!["Default"]);
        assert_eq!(startup_profile_name(root), "Default");
    }

    #[test]
    fn missing_cli_named_profile_or_file_fails_explicitly() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_startup(Some(dir.path()), Some("Missing"), None).is_err());
        assert!(load_startup(Some(dir.path()), Some("/nonexistent/korterm/p.yaml"), None).is_err());
        assert!(load_startup(Some(dir.path()), Some("Default"), None).is_ok());
    }

    #[test]
    fn legacy_extra_profiles_materialize_into_profiles_dir_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let config_path = root.join("config.yaml");
        std::fs::write(
            &config_path,
            "default_profile: Work\nprofiles:\n  - name: Work\n    font:\n      size: 16\n  - name: Play\n    font:\n      size: 11\n  - name: Default\n    font:\n      size: 10\n",
        )
        .unwrap();
        let (active, settings, extra) = load_startup(Some(root), None, None).unwrap();
        assert_eq!(active.target, ProfileTarget::Named("Default".into()));
        assert_eq!(settings.font.size, 16.0);
        let mut themes = korterm_render::Theme::builtin();
        materialize_legacy_profiles(root, extra, &mut themes);
        assert_eq!(
            list_profiles(root),
            vec!["Default", "Default (legacy)", "Play"]
        );
        assert_eq!(
            Settings::load(&root.join("profiles/Play.yaml"))
                .unwrap()
                .font
                .size,
            11.0
        );
        assert_eq!(
            Settings::load(&root.join("profiles/Default (legacy).yaml"))
                .unwrap()
                .font
                .size,
            10.0
        );
    }

    #[test]
    fn reserved_default_is_case_insensitive_and_deleted_file_keeps_same_app_id() {
        assert!(validate_profile_name("default", false).is_err());
        assert!(validate_profile_name("DEFAULT", false).is_err());

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ephemeral.yaml");
        std::fs::write(&file, "").unwrap();
        let rel_target = parse_cli_target("./ephemeral.yaml", Some(dir.path())).unwrap();
        let abs_target = ProfileTarget::File(file.clone());
        let id_before = application_id(Some(&rel_target));
        assert_eq!(id_before, application_id(Some(&abs_target)));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(application_id(Some(&rel_target)), id_before);

        // Oversized or directory `active-profile` falls back cleanly to Default.
        let pointer = dir.path().join(STARTUP_PROFILE_FILE);
        std::fs::create_dir(&pointer).unwrap();
        assert_eq!(startup_profile_name(dir.path()), DEFAULT_PROFILE);
        std::fs::remove_dir(&pointer).unwrap();
        std::fs::write(
            &pointer,
            "A".repeat((MAX_STARTUP_PROFILE_BYTES as usize) + 1),
        )
        .unwrap();
        assert_eq!(startup_profile_name(dir.path()), DEFAULT_PROFILE);
    }
}
