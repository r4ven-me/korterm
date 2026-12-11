//! AI profiles: which provider to talk to, with what model and address. The API key is not
//! here; it lives in the system's Secret Service, keyed by the profile id (see
//! `korterm-ui/src/keyring.rs`). The file is `ai.yaml` next to `config.yaml`, written through
//! `korterm_core::files::write_private`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::provider_search::SearchAdapter;

fn discard_legacy<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    let _ = serde::de::IgnoredAny::deserialize(deserializer)?;
    Ok(())
}

/// The provider kind a profile uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    /// The built-in echo backend, for trying the panel with no network and for tests.
    #[default]
    Mock,
    /// An OpenAI-compatible `/chat/completions` API: OpenAI itself, Ollama, LM Studio, Kimi.
    OpenAi,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mock => "mock",
            Self::OpenAi => "openai",
        }
    }
}

/// One provider setup. `endpoint` is the API base, the part before `/chat/completions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    /// Stable id; the Secret Service entry of the API key is keyed by it.
    pub id: String,
    /// What the user calls this profile.
    pub name: String,
    pub provider: ProviderKind,
    pub endpoint: String,
    pub model: String,
    /// Wire format of the provider search subrequest; chat remains OpenAI-compatible.
    #[serde(
        rename = "search-adapter",
        skip_serializing_if = "crate::provider_search::SearchAdapter::is_auto"
    )]
    pub search_adapter: crate::provider_search::SearchAdapter,
    /// Existing KorTerm SSH host whose network should carry this profile's API requests.
    #[serde(rename = "ssh-proxy", skip_serializing_if = "Option::is_none")]
    pub ssh_proxy: Option<String>,
    /// Disables TLS certificate and hostname verification for this profile (off by default).
    #[serde(rename = "ignore-tls-verify", skip_serializing_if = "is_false")]
    pub ignore_tls_verify: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            provider: ProviderKind::Mock,
            endpoint: String::new(),
            model: String::new(),
            search_adapter: crate::provider_search::SearchAdapter::Auto,
            ssh_proxy: None,
            ignore_tls_verify: false,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The whole `ai.yaml`: the profiles, the active one, and the width the chat panel had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profiles {
    #[serde(rename = "response-language")]
    pub response_language: ResponseLanguage,
    /// User-authored additions; never replaces the trusted environment instructions.
    #[serde(rename = "additional-instructions")]
    pub additional_instructions: String,
    /// Id of the profile new conversations use.
    pub active: String,
    /// Width of the chat panel in pixels, remembered between runs.
    #[serde(rename = "panel-width")]
    pub panel_width: i32,
    /// Height of the multiline prompt editor in pixels.
    #[serde(rename = "input-height")]
    pub input_height: i32,
    /// Number of days to keep archived AI conversations. Zero disables automatic cleanup.
    #[serde(rename = "history-retention-days")]
    pub history_retention_days: u32,
    #[serde(
        rename = "allow-command-execution",
        skip_serializing,
        deserialize_with = "discard_legacy"
    )]
    legacy_execution: (),
    /// Sends the chat prompt on Enter; Shift+Enter then adds a line break.
    #[serde(rename = "send-on-enter", skip_serializing_if = "is_false")]
    pub send_on_enter: bool,
    /// Allows the user to insert command-card text into the bound PTY.
    #[serde(rename = "allow-command-insert", skip_serializing_if = "is_false")]
    pub allow_command_insert: bool,
    /// Allows the user to run command-card text by sending one trailing Enter to the bound PTY.
    #[serde(rename = "allow-command-run", skip_serializing_if = "is_false")]
    pub allow_command_run: bool,
    #[serde(
        rename = "skip-prompt-check",
        skip_serializing,
        deserialize_with = "discard_legacy"
    )]
    legacy_prompt_check: (),
    /// Content limits; independent of command syntax and execution permissions.
    #[serde(
        rename = "content-limits",
        skip_serializing_if = "ContentLimits::is_default"
    )]
    pub content_limits: ContentLimits,
    /// Agent tools (web search, command execution). Everything is off by default.
    pub agent: AgentSettings,
    #[serde(rename = "profiles")]
    list: Vec<Profile>,
}

/// Where the web search of the agent comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchSource {
    /// A search API the user configures: the model gets a `web_search` tool.
    #[default]
    Api,
    /// The provider's own web search (OpenRouter `web` plugin).
    Provider,
    /// Both of the above.
    Both,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchBackend {
    #[default]
    Searxng,
    Brave,
    Tavily,
}

impl WebSearchSettings {
    /// The address the search goes to: the configured one or the default of the backend,
    /// without a trailing slash. A stored API key is bound to it.
    pub fn effective_endpoint(&self) -> String {
        let configured = self.endpoint.trim();
        let endpoint = if configured.is_empty() {
            self.backend.default_endpoint()
        } else {
            configured
        };
        endpoint.trim_end_matches('/').to_string()
    }
}

impl SearchBackend {
    /// The stable name used to bind a stored API key to this backend.
    pub fn id(self) -> &'static str {
        match self {
            Self::Searxng => "searxng",
            Self::Brave => "brave",
            Self::Tavily => "tavily",
        }
    }

    /// The address used when the settings field is empty. SearXNG has none: it is self-hosted.
    pub fn default_endpoint(self) -> &'static str {
        match self {
            Self::Searxng => "",
            Self::Brave => "https://api.search.brave.com/res/v1/web/search",
            Self::Tavily => "https://api.tavily.com/search",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebSearchSettings {
    pub enabled: bool,
    pub source: SearchSource,
    pub backend: SearchBackend,
    /// API address of the search backend; empty selects the backend's default.
    pub endpoint: String,
    #[serde(rename = "max-results")]
    pub max_results: u32,
    /// When not empty, only results from these domains (and their subdomains) are used.
    #[serde(rename = "allowed-domains")]
    pub allowed_domains: Vec<String>,
    /// Results from these domains (and their subdomains) are dropped.
    #[serde(rename = "blocked-domains")]
    pub blocked_domains: Vec<String>,
}

impl Default for WebSearchSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            source: SearchSource::Api,
            backend: SearchBackend::Searxng,
            endpoint: String::new(),
            max_results: 5,
            allowed_domains: Vec::new(),
            blocked_domains: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::manual_non_exhaustive)] // Unit field consumes legacy YAML, not an API extensibility marker.
pub struct AgentSettings {
    /// Most tool rounds of one answer.
    #[serde(rename = "max-steps")]
    pub max_steps: u32,
    #[serde(rename = "web-search")]
    pub web_search: WebSearchSettings,
    /// Fetch public pages. Separate from the selected search source; off by default.
    #[serde(rename = "web-fetch")]
    pub web_fetch: bool,
    /// Model-requested terminal input. Separate from command-card permissions.
    #[serde(rename = "run-command")]
    pub run_command: bool,
    #[serde(
        rename = "commands",
        skip_serializing,
        deserialize_with = "discard_legacy"
    )]
    legacy_commands: (),
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            max_steps: 8,
            web_search: WebSearchSettings::default(),
            web_fetch: false,
            run_command: false,
            legacy_commands: (),
        }
    }
}

pub const MAX_STEPS_RANGE: std::ops::RangeInclusive<u32> = 1..=30;
pub const SEARCH_RESULTS_RANGE: std::ops::RangeInclusive<u32> = 1..=10;
pub const CONTENT_CHARS_RANGE: std::ops::RangeInclusive<u32> = 1..=1_000_000;
pub const COMMAND_CAPTURE_KB_RANGE: std::ops::RangeInclusive<u32> = 1..=4096;
pub const EPISODE_CAPTURE_MINUTES_RANGE: std::ops::RangeInclusive<u32> = 1..=1440;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::manual_non_exhaustive)] // Unit field consumes legacy YAML without retaining permissions.
pub struct ContentLimits {
    #[serde(rename = "episode-capture-kb", alias = "command-capture-kb")]
    pub episode_capture_kb: u32,
    #[serde(rename = "episode-capture-minutes")]
    pub episode_capture_minutes: u32,
    #[serde(
        rename = "last-command-chars",
        skip_serializing,
        deserialize_with = "discard_legacy"
    )]
    legacy_last_command: (),
    #[serde(rename = "attachment-chars")]
    pub attachment_chars: u32,
}

impl Default for ContentLimits {
    fn default() -> Self {
        Self {
            episode_capture_kb: 64,
            episode_capture_minutes: 10,
            legacy_last_command: (),
            attachment_chars: 16_000,
        }
    }
}

impl ContentLimits {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }

    fn sanitize(&mut self) {
        self.episode_capture_minutes = self.episode_capture_minutes.clamp(
            *EPISODE_CAPTURE_MINUTES_RANGE.start(),
            *EPISODE_CAPTURE_MINUTES_RANGE.end(),
        );
        self.episode_capture_kb = self.episode_capture_kb.clamp(
            *COMMAND_CAPTURE_KB_RANGE.start(),
            *COMMAND_CAPTURE_KB_RANGE.end(),
        );
        self.attachment_chars = self
            .attachment_chars
            .clamp(*CONTENT_CHARS_RANGE.start(), *CONTENT_CHARS_RANGE.end());
    }
}

impl AgentSettings {
    fn sanitize(&mut self) -> Result<(), Error> {
        let clamp = |value: &mut u32, range: &std::ops::RangeInclusive<u32>| {
            *value = (*value).clamp(*range.start(), *range.end());
        };
        clamp(&mut self.max_steps, &MAX_STEPS_RANGE);
        clamp(&mut self.web_search.max_results, &SEARCH_RESULTS_RANGE);
        for list in [
            &mut self.web_search.allowed_domains,
            &mut self.web_search.blocked_domains,
        ] {
            list.iter_mut()
                .for_each(|item| *item = item.trim().to_string());
            list.retain(|item| !item.is_empty());
            // A dropped domain would be one the user asked to block or allow.
            if list.len() > 256 {
                return Err(Error::Invalid(
                    "at most 256 domains are allowed in each web search domain list",
                ));
            }
        }
        Ok(())
    }

    /// Whether any tool is on; only then does a request carry tools.
    pub fn any_tool(&self) -> bool {
        self.web_search.enabled || self.web_fetch || self.run_command
    }
}

impl Default for Profiles {
    fn default() -> Self {
        Self {
            response_language: ResponseLanguage::Terminal,
            additional_instructions: String::new(),
            active: "local-mock".to_string(),
            panel_width: DEFAULT_PANEL_WIDTH,
            input_height: DEFAULT_INPUT_HEIGHT,
            history_retention_days: 0,
            legacy_execution: (),
            send_on_enter: false,
            allow_command_insert: false,
            allow_command_run: false,
            legacy_prompt_check: (),
            content_limits: ContentLimits::default(),
            agent: AgentSettings::default(),
            list: vec![
                Profile {
                    id: "local-mock".to_string(),
                    name: "Mock (offline test)".to_string(),
                    provider: ProviderKind::Mock,
                    endpoint: String::new(),
                    model: String::new(),
                    ssh_proxy: None,
                    ignore_tls_verify: false,
                    search_adapter: SearchAdapter::Auto,
                },
                Profile {
                    id: "openai".to_string(),
                    name: "OpenAI-compatible".to_string(),
                    provider: ProviderKind::OpenAi,
                    endpoint: "https://api.openai.com/v1".to_string(),
                    model: "gpt-4o-mini".to_string(),
                    ssh_proxy: None,
                    ignore_tls_verify: false,
                    search_adapter: SearchAdapter::Auto,
                },
                Profile {
                    id: "openrouter".to_string(),
                    name: "OpenRouter".to_string(),
                    provider: ProviderKind::OpenAi,
                    endpoint: "https://openrouter.ai/api/v1".to_string(),
                    model: "openrouter/auto".to_string(),
                    ssh_proxy: None,
                    ignore_tls_verify: false,
                    search_adapter: SearchAdapter::Openrouter,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResponseLanguage {
    #[default]
    Terminal,
    En,
    Ru,
}

impl Profiles {
    pub fn assistant_instructions(&self, terminal_russian: bool) -> String {
        let russian = match self.response_language {
            ResponseLanguage::Terminal => terminal_russian,
            ResponseLanguage::En => false,
            ResponseLanguage::Ru => true,
        };
        let mut instructions = if russian {
            "Respond in Russian."
        } else {
            "Respond in English."
        }
        .to_string();
        if !self.additional_instructions.trim().is_empty() {
            instructions.push_str("\n\nAdditional user instructions:\n");
            instructions.push_str(self.additional_instructions.trim());
        }
        instructions
    }
}

/// The width the chat panel starts with, before the user ever drags it.
pub const DEFAULT_PANEL_WIDTH: i32 = 340;

/// Bounds of the panel width the slider and the file accept.
pub const PANEL_WIDTH_RANGE: std::ops::RangeInclusive<i32> = 240..=900;

/// Prompt-editor defaults and bounds. The transcript always keeps useful space above it.
pub const DEFAULT_INPUT_HEIGHT: i32 = 96;
pub const INPUT_HEIGHT_RANGE: std::ops::RangeInclusive<i32> = 64..=320;
pub const HISTORY_RETENTION_DAYS_RANGE: std::ops::RangeInclusive<u32> = 0..=3650;

impl Profiles {
    /// Reads the file; a missing one is not an error but the defaults.
    pub fn load(path: &Path) -> Result<Self, Error> {
        match Self::load_existing(path) {
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            result => result,
        }
    }

    /// Implicit panel updates must not recreate a missing file from startup defaults.
    fn load_existing(path: &Path) -> Result<Self, Error> {
        let text = fs::read_to_string(path)?;
        let mut profiles: Self = serde_yaml_ng::from_str(&text).map_err(Error::Parse)?;
        if !profiles
            .list
            .iter()
            .any(|profile| profile.id == profiles.active)
        {
            profiles.active = profiles
                .list
                .first()
                .map(|profile| profile.id.clone())
                .unwrap_or_default();
        }
        profiles.panel_width = profiles
            .panel_width
            .clamp(*PANEL_WIDTH_RANGE.start(), *PANEL_WIDTH_RANGE.end());
        profiles.input_height = profiles
            .input_height
            .clamp(*INPUT_HEIGHT_RANGE.start(), *INPUT_HEIGHT_RANGE.end());
        profiles.history_retention_days = profiles.history_retention_days.clamp(
            *HISTORY_RETENTION_DAYS_RANGE.start(),
            *HISTORY_RETENTION_DAYS_RANGE.end(),
        );
        profiles.agent.sanitize()?;
        profiles.content_limits.sanitize();
        Ok(profiles)
    }

    /// Persist a profile pick immediately, keeping newer settings from other windows.
    /// Geometry is the panel's only debounced state and must survive the selection too.
    pub fn save_selection(&self, path: &Path, id: &str) -> Result<(), Error> {
        let mut latest = Self::load_existing(path)?;
        if !latest.list().iter().any(|profile| profile.id == id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the selected AI profile no longer exists",
            )
            .into());
        }
        latest.active = id.to_string();
        latest.panel_width = self.panel_width;
        latest.input_height = self.input_height;
        latest.save(path)
    }

    /// Merge only the panel's geometry. Never write its stale active profile or preferences.
    pub fn save_geometry(&self, path: &Path) -> Result<(), Error> {
        let mut latest = Self::load_existing(path)?;
        latest.panel_width = self.panel_width;
        latest.input_height = self.input_height;
        latest.save(path)
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let text = serde_yaml_ng::to_string(self).map_err(Error::Parse)?;
        // Match write_private's established symlink behaviour, then keep backup and write bound
        // to that resolved file rather than resolving the user path twice.
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        // Keep the original bytes before the first schema rewrite. Never follow a backup symlink
        // or overwrite a previous backup. Keys remain in Secret Service and are not read here.
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&target)
        {
            Ok(mut original) => {
                // A failed load must never be replaced with this instance's defaults.
                let _ = Self::load(&target)?;
                let backup = target.with_extension("yaml.pre-universal.bak");
                let backup_tmp =
                    backup.with_extension(format!("pre-universal.bak.{}.tmp", std::process::id()));
                let _ = fs::remove_file(&backup_tmp);
                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&backup_tmp)
                {
                    Ok(mut file) => {
                        let copied =
                            std::io::copy(&mut original, &mut file).and_then(|_| file.sync_all());
                        if let Err(err) = copied {
                            let _ = fs::remove_file(&backup_tmp);
                            return Err(err.into());
                        }
                        if let Err(err) = fs::hard_link(&backup_tmp, &backup) {
                            let _ = fs::remove_file(&backup_tmp);
                            if err.kind() != io::ErrorKind::AlreadyExists {
                                return Err(err.into());
                            }
                            let metadata = fs::symlink_metadata(&backup)?;
                            if !metadata.is_file()
                                || metadata.uid() != unsafe { libc::geteuid() }
                                || metadata.permissions().mode() & 0o777 != 0o600
                            {
                                return Err(
                                    io::Error::other("unsafe AI migration backup path").into()
                                );
                            }
                        } else {
                            if let Some(parent) = backup.parent() {
                                let dir = fs::File::open(parent)?;
                                dir.sync_all()?;
                            }
                            let _ = fs::remove_file(&backup_tmp);
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                        let _ = fs::remove_file(&backup_tmp);
                        let metadata = fs::symlink_metadata(&backup)?;
                        // SAFETY: geteuid reads process metadata and has no side effects.
                        if !metadata.is_file()
                            || metadata.uid() != unsafe { libc::geteuid() }
                            || metadata.permissions().mode() & 0o777 != 0o600
                        {
                            return Err(io::Error::other("unsafe AI migration backup path").into());
                        }
                    }
                    Err(err) => return Err(err.into()),
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            Err(err) => return Err(err.into()),
        }
        Ok(korterm_core::files::write_private(&target, &text)?)
    }

    /// The profile new conversations use, or the first one; `None` only when the list is empty.
    pub fn active(&self) -> Option<&Profile> {
        self.list
            .iter()
            .find(|profile| profile.id == self.active)
            .or(self.list.first())
    }

    pub fn list(&self) -> &[Profile] {
        &self.list
    }

    pub fn list_mut(&mut self) -> &mut Vec<Profile> {
        &mut self.list
    }

    /// Replaces or appends the profile with the same id.
    pub fn upsert(&mut self, profile: Profile) {
        if let Some(existing) = self.list.iter_mut().find(|p| p.id == profile.id) {
            *existing = profile;
        } else {
            self.list.push(profile);
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.list.retain(|profile| profile.id != id);
        if self.active == id {
            self.active = self
                .list
                .first()
                .map(|profile| profile.id.clone())
                .unwrap_or_default();
        }
    }
}

/// The path of the profiles file inside KorTerm's config directory.
pub fn default_path(config_dir: &Path) -> PathBuf {
    config_dir.join("ai.yaml")
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Parse(serde_yaml_ng::Error),
    /// A value the configuration refuses instead of silently shortening.
    Invalid(&'static str),
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Parse(err) => write!(f, "{err}"),
            Self::Invalid(reason) => write!(f, "invalid AI configuration: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_persisted_before_an_immediate_reload() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        let panel = Profiles::default();
        panel.save(&path).unwrap();
        let next = panel.list()[1].id.clone();
        panel.save_selection(&path, &next).unwrap();
        assert_eq!(Profiles::load(&path).unwrap().active, next);
    }

    #[test]
    fn selection_keeps_newer_preferences_and_pending_geometry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        let mut panel = Profiles::default();
        panel.save(&path).unwrap();
        let mut newer = Profiles::load(&path).unwrap();
        newer.agent.max_steps = 13;
        newer.additional_instructions = "New preferences".into();
        newer.save(&path).unwrap();
        panel.panel_width = 512;
        panel.input_height = 200;
        let next = panel.list()[1].id.clone();
        panel.save_selection(&path, &next).unwrap();
        let stored = Profiles::load(&path).unwrap();
        assert_eq!(stored.active, next);
        assert_eq!(stored.agent.max_steps, 13);
        assert_eq!(stored.additional_instructions, "New preferences");
        assert_eq!(stored.panel_width, 512);
        assert_eq!(stored.input_height, 200);
    }

    #[test]
    fn invalid_selection_or_configuration_never_replaces_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        let panel = Profiles::default();
        panel.save(&path).unwrap();
        let original = fs::read(&path).unwrap();
        assert!(panel.save_selection(&path, "deleted_profile").is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::write(&path, "profiles: [broken").unwrap();
        assert!(panel.save_selection(&path, &panel.active).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "profiles: [broken");
    }

    #[test]
    fn panel_updates_refuse_a_disappeared_file_without_recreating_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        let panel = Profiles {
            additional_instructions: "Keep custom configuration".into(),
            ..Profiles::default()
        };
        panel.save(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let next = panel.list()[1].id.clone();
        assert!(matches!(panel.save_selection(&path, &next),
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound));
        assert!(matches!(panel.save_geometry(&path),
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound));
        assert!(!path.exists());
        // Startup still has its documented defaults; implicit updates do not persist them.
        assert_eq!(
            Profiles::load(&path).unwrap().active,
            Profiles::default().active
        );
        assert!(!path.exists());
    }

    #[test]
    fn delayed_geometry_keeps_newer_preferences_profiles_and_active_selection() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        let mut panel = Profiles::default();
        panel.save(&path).unwrap();
        let selected = panel.list()[1].id.clone();
        panel.save_selection(&path, &selected).unwrap();
        let mut newer = Profiles::load(&path).unwrap();
        newer.active = newer.list()[2].id.clone();
        newer.agent.max_steps = 17;
        newer.additional_instructions = "Updated after the pick".into();
        newer.upsert(Profile {
            id: "new_profile".into(),
            name: "New profile".into(),
            ..Profile::default()
        });
        newer.save(&path).unwrap();
        panel.panel_width = 600;
        panel.input_height = 240;
        panel.save_geometry(&path).unwrap();
        let stored = Profiles::load(&path).unwrap();
        assert_eq!(stored.active, newer.active);
        assert_eq!(stored.agent, newer.agent);
        assert_eq!(
            stored.additional_instructions,
            newer.additional_instructions
        );
        assert_eq!(stored.list(), newer.list());
        assert_eq!(stored.panel_width, 600);
        assert_eq!(stored.input_height, 240);
    }

    #[test]
    fn geometry_after_a_failed_pick_does_not_restore_a_deleted_profile() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        let mut panel = Profiles::default();
        panel.save(&path).unwrap();
        let deleted = panel.list()[1].id.clone();
        let mut newer = Profiles::load(&path).unwrap();
        newer.list_mut().retain(|profile| profile.id != deleted);
        newer.additional_instructions = "Keep the new file".into();
        newer.save(&path).unwrap();
        panel.panel_width = 640;
        assert!(panel.save_selection(&path, &deleted).is_err());
        panel.save_geometry(&path).unwrap();
        let stored = Profiles::load(&path).unwrap();
        assert_eq!(stored.list(), newer.list());
        assert_eq!(stored.active, newer.active);
        assert_eq!(
            stored.additional_instructions,
            newer.additional_instructions
        );
        assert_eq!(stored.panel_width, 640);
    }

    #[test]
    fn web_fetch_permission_defaults_off_and_round_trips() {
        let old: AgentSettings = serde_yaml_ng::from_str("max-steps: 8\n").unwrap();
        assert!(!old.web_fetch);
        let mut settings = old;
        settings.web_fetch = true;
        let yaml = serde_yaml_ng::to_string(&settings).unwrap();
        assert!(yaml.contains("web-fetch: true"));
        assert!(
            serde_yaml_ng::from_str::<AgentSettings>(&yaml)
                .unwrap()
                .web_fetch
        );
    }

    #[test]
    fn episode_capture_minutes_default_roundtrip_and_bounds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        fs::write(&path, "content-limits:\n  episode-capture-kb: 128\n").unwrap();
        assert_eq!(
            Profiles::load(&path)
                .unwrap()
                .content_limits
                .episode_capture_minutes,
            10
        );
        for (requested, expected) in [(30, 30), (0, 1), (u32::MAX, 1440)] {
            let mut profiles = Profiles::default();
            profiles.content_limits.episode_capture_minutes = requested;
            profiles.save(&path).unwrap();
            let loaded = Profiles::load(&path).unwrap();
            assert_eq!(loaded.content_limits.episode_capture_minutes, expected);
            assert!(fs::read_to_string(&path)
                .unwrap()
                .contains("episode-capture-minutes:"));
        }
    }

    #[test]
    fn model_run_command_defaults_off_and_is_independent_of_card_permissions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        let mut profiles = Profiles::default();
        assert!(!profiles.agent.run_command);
        profiles.allow_command_insert = true;
        profiles.allow_command_run = true;
        assert!(crate::agent::tool_definitions(&profiles.agent).is_empty());
        profiles.agent.run_command = true;
        profiles.allow_command_insert = false;
        profiles.allow_command_run = false;
        profiles.save(&path).unwrap();
        let loaded = Profiles::load(&path).unwrap();
        assert!(loaded.agent.run_command);
        assert!(loaded.agent.any_tool());
        assert!(!loaded.allow_command_insert);
        assert!(!loaded.allow_command_run);
        assert_eq!(
            crate::agent::tool_definitions(&loaded.agent)[0]["function"]["name"],
            "run_command"
        );
    }

    #[test]
    fn legacy_permissions_are_discarded_without_losing_profiles_and_original_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        let legacy = "active: synthetic-profile\nallow-command-execution: true\nskip-prompt-check: true\nagent:\n  commands:\n    enabled: true\n    allow: ['*']\n    timeout-secs: 60\n    max-output-kb: 16\ncontent-limits:\n  command-capture-kb: 128\n  last-command-chars: 6000\nprofiles:\n  - id: synthetic-profile\n    name: Preserved\n    provider: openai\n    endpoint: https://example.invalid/v1\n    model: preserved-model\n";
        fs::write(&path, legacy).unwrap();
        let profiles = Profiles::load(&path).unwrap();
        assert_eq!(profiles.active().unwrap().id, "synthetic-profile");
        assert_eq!(profiles.active().unwrap().model, "preserved-model");
        assert_eq!(profiles.content_limits.episode_capture_kb, 128);
        assert!(!profiles.agent.any_tool());
        assert!(crate::agent::tool_definitions(&profiles.agent).is_empty());
        profiles.save(&path).unwrap();
        let serialized = fs::read_to_string(&path).unwrap();
        for removed in [
            "allow-command-execution",
            "skip-prompt-check",
            "commands:",
            "last-command-chars",
            "command-capture-kb",
        ] {
            assert!(!serialized.contains(removed), "{removed}");
        }
        assert_eq!(
            fs::read_to_string(path.with_extension("yaml.pre-universal.bak")).unwrap(),
            legacy
        );
        assert_eq!(
            Profiles::load(&path).unwrap().active().unwrap().id,
            "synthetic-profile"
        );
        profiles.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(path.with_extension("yaml.pre-universal.bak")).unwrap(),
            legacy
        );
    }

    #[test]
    fn invalid_existing_configuration_is_not_replaced_by_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        fs::write(&path, "profiles: [broken").unwrap();
        assert!(Profiles::default().save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "profiles: [broken");
    }

    #[test]
    fn migration_preserves_a_user_configuration_symlink() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("real.yaml");
        let link = directory.path().join("ai.yaml");
        let original = "active: local-mock\nallow-command-execution: true\n";
        fs::write(&target, original).unwrap();
        symlink(&target, &link).unwrap();
        Profiles::load(&link).unwrap().save(&link).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(
            fs::read_to_string(target.with_extension("yaml.pre-universal.bak")).unwrap(),
            original
        );
    }

    #[test]
    fn migration_backup_is_private_and_never_follows_a_symlink() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ai.yaml");
        fs::write(&path, "active: local-mock\n").unwrap();
        Profiles::load(&path).unwrap().save(&path).unwrap();
        let backup = path.with_extension("yaml.pre-universal.bak");
        assert_eq!(
            fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_file(&backup).unwrap();
        let other = directory.path().join("unrelated");
        fs::write(&other, "unchanged").unwrap();
        symlink(&other, &backup).unwrap();
        // A hostile path prevents migration rather than pretending a backup exists.
        assert!(Profiles::load(&path).unwrap().save(&path).is_err());
        assert_eq!(fs::read_to_string(other).unwrap(), "unchanged");
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let profiles = Profiles::load(&dir.path().join("ai.yaml")).unwrap();
        assert_eq!(profiles.active, "local-mock");
        assert_eq!(profiles.active().unwrap().provider, ProviderKind::Mock);
        assert_eq!(profiles.panel_width, DEFAULT_PANEL_WIDTH);
        assert_eq!(profiles.input_height, DEFAULT_INPUT_HEIGHT);
        let openrouter = profiles
            .list()
            .iter()
            .find(|profile| profile.id == "openrouter")
            .expect("OpenRouter preset");
        assert_eq!(openrouter.endpoint, "https://openrouter.ai/api/v1");
        assert!(openrouter.model.contains('/'));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai.yaml");
        let mut profiles = Profiles {
            panel_width: 400,
            input_height: 180,
            ..Profiles::default()
        };
        profiles.upsert(Profile {
            id: "ollama".to_string(),
            name: "Ollama".to_string(),
            provider: ProviderKind::OpenAi,
            endpoint: "http://localhost:11434/v1".to_string(),
            model: "qwen3".to_string(),
            ssh_proxy: Some("gpu-server".to_string()),
            ignore_tls_verify: false,
            search_adapter: SearchAdapter::Auto,
        });
        profiles.active = "ollama".to_string();
        profiles.save(&path).unwrap();

        let loaded = Profiles::load(&path).unwrap();
        assert_eq!(loaded, profiles);
        let text = fs::read_to_string(&path).unwrap();
        for forbidden in ["api-key", "api_key", "secret", "password", "bearer"] {
            assert!(
                !text.contains(forbidden),
                "no key material in the file: {text}"
            );
        }
    }

    #[test]
    fn an_unknown_active_id_falls_back_to_the_first_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai.yaml");
        fs::write(&path, "active: gone\nprofiles: []\n").unwrap();
        let loaded = Profiles::load(&path).unwrap();
        assert_eq!(loaded.active, "");
        assert!(loaded.active().is_none());
    }

    #[test]
    fn removing_the_active_profile_moves_the_selection() {
        let mut profiles = Profiles {
            active: "openai".to_string(),
            ..Profiles::default()
        };
        profiles.remove("openai");
        assert_eq!(profiles.active, "local-mock");
        profiles.remove("local-mock");
        assert_eq!(profiles.active, "openrouter");
        profiles.remove("openrouter");
        assert_eq!(profiles.active, "");
    }

    #[test]
    fn panel_dimensions_are_clamped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai.yaml");
        fs::write(&path, "panel-width: 10\ninput-height: 5\n").unwrap();
        let profiles = Profiles::load(&path).unwrap();
        assert_eq!(profiles.panel_width, 240);
        assert_eq!(profiles.input_height, 64);
        fs::write(&path, "panel-width: 5000\ninput-height: 900\n").unwrap();
        let profiles = Profiles::load(&path).unwrap();
        assert_eq!(profiles.panel_width, 900);
        assert_eq!(profiles.input_height, 320);
    }

    #[test]
    fn ignore_tls_verify_defaults_off_round_trips_and_is_omitted_when_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai.yaml");
        let mut profiles = Profiles::default();
        assert!(!profiles.list().iter().any(|p| p.ignore_tls_verify));
        profiles.save(&path).unwrap();
        assert!(!fs::read_to_string(&path)
            .unwrap()
            .contains("ignore-tls-verify"));
        assert!(!Profiles::load(&path)
            .unwrap()
            .list()
            .iter()
            .any(|p| p.ignore_tls_verify));

        profiles.upsert(Profile {
            id: "lan".to_string(),
            name: "LAN".to_string(),
            provider: ProviderKind::OpenAi,
            endpoint: "https://llm.example.com/v1".to_string(),
            model: "model".to_string(),
            ssh_proxy: None,
            ignore_tls_verify: true,
            search_adapter: SearchAdapter::Auto,
        });
        profiles.save(&path).unwrap();
        assert!(fs::read_to_string(&path)
            .unwrap()
            .contains("ignore-tls-verify: true"));
        let loaded = Profiles::load(&path).unwrap();
        assert!(
            loaded
                .list()
                .iter()
                .find(|p| p.id == "lan")
                .unwrap()
                .ignore_tls_verify
        );
    }

    #[test]
    fn send_on_enter_defaults_off_round_trips_and_is_omitted_when_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai.yaml");
        let mut profiles = Profiles::default();
        assert!(!profiles.send_on_enter);
        profiles.save(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("send-on-enter"));
        assert!(!Profiles::load(&path).unwrap().send_on_enter);
        profiles.send_on_enter = true;
        profiles.save(&path).unwrap();
        assert!(Profiles::load(&path).unwrap().send_on_enter);
    }

    #[test]
    fn command_actions_default_off_and_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai.yaml");
        let mut profiles = Profiles::default();
        assert!(!profiles.allow_command_insert);
        assert!(!profiles.allow_command_run);
        profiles.allow_command_insert = true;
        profiles.allow_command_run = true;
        profiles.save(&path).unwrap();
        let loaded = Profiles::load(&path).unwrap();
        assert!(loaded.allow_command_insert);
        assert!(loaded.allow_command_run);
    }

    #[test]
    fn response_language_follows_terminal_unless_overridden() {
        let mut profiles = Profiles::default();
        assert_eq!(
            profiles.assistant_instructions(false),
            "Respond in English."
        );
        assert_eq!(profiles.assistant_instructions(true), "Respond in Russian.");
        profiles.response_language = ResponseLanguage::En;
        assert_eq!(profiles.assistant_instructions(true), "Respond in English.");
        profiles.response_language = ResponseLanguage::Ru;
        assert_eq!(
            profiles.assistant_instructions(false),
            "Respond in Russian."
        );
        profiles.additional_instructions = "  Be concise.  ".into();
        assert_eq!(
            profiles.assistant_instructions(false),
            "Respond in Russian.\n\nAdditional user instructions:\nBe concise."
        );
    }

    #[test]
    fn assistant_preferences_round_trip_and_old_files_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai.yaml");
        fs::write(&path, "active: local-mock\n").unwrap();
        let mut profiles = Profiles::load(&path).unwrap();
        assert_eq!(profiles.response_language, ResponseLanguage::Terminal);
        assert!(profiles.additional_instructions.is_empty());
        profiles.response_language = ResponseLanguage::Ru;
        profiles.additional_instructions = "Explain briefly.".into();
        profiles.save(&path).unwrap();
        let loaded = Profiles::load(&path).unwrap();
        assert_eq!(loaded.response_language, ResponseLanguage::Ru);
        assert_eq!(loaded.additional_instructions, "Explain briefly.");
    }
}
