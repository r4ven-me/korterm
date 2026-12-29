//! KorTerm credential schema backed by `kor_desktop::keyring::SecretStore`.
//!
//! Preserves existing Secret Service attribute schemas (`host`, `identity-file`, `ai-profile`,
//! `search-backend`, `search-endpoint`) under `application=korterm` for backward compatibility.

use zeroize::Zeroizing;

pub use kor_desktop::keyring::KeyringError;

fn store_handle() -> kor_desktop::keyring::SecretStore {
    kor_desktop::keyring::SecretStore::new("korterm")
}

#[derive(Debug, Clone, Copy)]
enum SecretId<'a> {
    Password {
        host: &'a str,
    },
    IdentityPassphrase {
        host: &'a str,
        identity_file: &'a std::path::Path,
    },
    RecordingPassword,
    /// A versioned, destination-bound AI credential identity (never the legacy profile id).
    AiApiKey {
        profile: &'a str,
    },
    /// The key of the agent's web search API. One entry per backend, so a Brave key never
    /// goes to Tavily or to a SearXNG address.
    SearchApiKey {
        backend: &'a str,
        endpoint: &'a str,
    },
    /// The first, unbound search key entry. It is only deleted, never read.
    LegacySearchApiKey,
}

impl SecretId<'_> {
    fn kind(self) -> &'static str {
        match self {
            Self::Password { .. } => "ssh-password",
            Self::IdentityPassphrase { .. } => "ssh-identity-passphrase",
            Self::RecordingPassword => "recording-password",
            Self::AiApiKey { .. } => "ai-api-key-v2",
            Self::SearchApiKey { .. } => "ai-search-api-key-v3",
            Self::LegacySearchApiKey => "ai-search-api-key",
        }
    }

    fn extra_attributes(self) -> Result<Vec<(&'static str, String)>, KeyringError> {
        match self {
            Self::Password { host } => Ok(vec![("host", host.to_string())]),
            Self::IdentityPassphrase {
                host,
                identity_file,
            } => {
                let path = identity_file.to_str().ok_or_else(|| {
                    KeyringError::Failed(
                        crate::i18n::text(
                            "the identity file path is not valid UTF-8",
                            "путь к файлу ключа не является допустимым UTF-8",
                        )
                        .into(),
                    )
                })?;
                Ok(vec![
                    ("host", host.to_string()),
                    ("identity-file", path.to_string()),
                ])
            }
            Self::RecordingPassword | Self::LegacySearchApiKey => Ok(Vec::new()),
            Self::SearchApiKey { backend, endpoint } => Ok(vec![
                ("search-backend", backend.to_string()),
                ("search-endpoint", endpoint.to_string()),
            ]),
            Self::AiApiKey { profile } => Ok(vec![("ai-profile", profile.to_string())]),
        }
    }

    #[cfg(test)]
    fn attributes(self) -> Result<std::collections::HashMap<String, String>, KeyringError> {
        let extra = self.extra_attributes()?;
        let refs: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (*k, v.as_str())).collect();
        store_handle().scoped_attributes(self.kind(), &refs)
    }

    fn label(self) -> String {
        match self {
            Self::Password { host } if crate::i18n::is_russian() => {
                format!("Пароль SSH KorTerm для {host}")
            }
            Self::Password { host } => format!("KorTerm SSH password for {host}"),
            Self::IdentityPassphrase {
                host,
                identity_file,
            } if crate::i18n::is_russian() => format!(
                "Парольная фраза ключа SSH KorTerm для {host} ({})",
                identity_file.display()
            ),
            Self::IdentityPassphrase {
                host,
                identity_file,
            } => format!(
                "KorTerm SSH key passphrase for {host} ({})",
                identity_file.display()
            ),
            Self::RecordingPassword => crate::i18n::text(
                "KorTerm session recording password",
                "Пароль записи сеанса KorTerm",
            )
            .into(),
            Self::AiApiKey { profile } if crate::i18n::is_russian() => {
                format!("Ключ API помощника KorTerm ({profile})")
            }
            Self::AiApiKey { profile } => format!("KorTerm AI assistant API key ({profile})"),
            Self::SearchApiKey { backend, endpoint } if crate::i18n::is_russian() => {
                format!("Ключ API веб-поиска помощника KorTerm ({backend}, {endpoint})")
            }
            Self::SearchApiKey { backend, endpoint } => {
                format!("KorTerm AI assistant web search API key ({backend}, {endpoint})")
            }
            Self::LegacySearchApiKey => "KorTerm AI assistant web search API key".to_string(),
        }
    }
}

pub async fn available() -> Result<(), KeyringError> {
    store_handle().available().await
}

pub async fn lookup(host: &str) -> Result<Option<Zeroizing<String>>, KeyringError> {
    lookup_secret(SecretId::Password { host }).await
}

pub async fn lookup_identity_passphrase(
    host: &str,
    identity_file: &std::path::Path,
) -> Result<Option<Zeroizing<String>>, KeyringError> {
    lookup_secret(SecretId::IdentityPassphrase {
        host,
        identity_file,
    })
    .await
}

/// The password used to decrypt korecord-compatible session archives, if one was remembered.
pub async fn lookup_recording_password() -> Result<Option<Zeroizing<String>>, KeyringError> {
    lookup_secret(SecretId::RecordingPassword).await
}

/// Shared identity for Secret Service and the in-memory fallback. Match the HTTP provider's
/// trailing-slash normalization; otherwise keep destinations distinct (including SSH routes).
/// Versioning deliberately excludes legacy profile-only credentials: users must re-enter them.
pub fn ai_credential_id(profile: &korterm_ai::Profile) -> String {
    format!(
        "ai-destination-v1:{}",
        serde_json::to_string(&(
            &profile.id,
            profile.provider,
            profile.endpoint.trim_end_matches('/'),
            &profile.ssh_proxy,
        ))
        .expect("credential identity contains only serializable profile fields")
    )
}

/// The in-memory fallback key of the web search API key of one backend and address.
pub fn search_credential_id(backend: &str, endpoint: &str) -> String {
    format!("ai-search-api-key-v3:{backend}:{endpoint}")
}

pub async fn lookup_search_api_key(
    backend: &str,
    endpoint: &str,
) -> Result<Option<Zeroizing<String>>, KeyringError> {
    lookup_secret(SecretId::SearchApiKey { backend, endpoint }).await
}

/// Stores the key for this backend and address, and drops the first, unbound entry.
pub async fn store_search_api_key(
    backend: &str,
    endpoint: &str,
    secret: &str,
) -> Result<(), KeyringError> {
    store_secret(SecretId::SearchApiKey { backend, endpoint }, secret).await?;
    let _ = remove_secret(SecretId::LegacySearchApiKey).await;
    Ok(())
}

/// Removes the key for this backend and address, and the first, unbound entry.
pub async fn remove_search_api_key(backend: &str, endpoint: &str) -> Result<(), KeyringError> {
    let _ = remove_secret(SecretId::LegacySearchApiKey).await;
    remove_secret(SecretId::SearchApiKey { backend, endpoint }).await
}

/// The destination-bound API key, if remembered. Never reads legacy profile-only entries.
pub async fn lookup_ai_api_key(
    profile: &korterm_ai::Profile,
) -> Result<Option<Zeroizing<String>>, KeyringError> {
    lookup_secret(SecretId::AiApiKey {
        profile: &ai_credential_id(profile),
    })
    .await
}

async fn lookup_secret(id: SecretId<'_>) -> Result<Option<Zeroizing<String>>, KeyringError> {
    let extra = id.extra_attributes()?;
    let refs: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (*k, v.as_str())).collect();
    store_handle().lookup_scoped(id.kind(), &refs).await
}

pub async fn store(host: &str, secret: &str) -> Result<(), KeyringError> {
    store_secret(SecretId::Password { host }, secret).await
}

pub async fn store_identity_passphrase(
    host: &str,
    identity_file: &std::path::Path,
    secret: &str,
) -> Result<(), KeyringError> {
    store_secret(
        SecretId::IdentityPassphrase {
            host,
            identity_file,
        },
        secret,
    )
    .await
}

/// Keeps the recording decryption password in Secret Service, replacing the previous value.
pub async fn store_recording_password(secret: &str) -> Result<(), KeyringError> {
    store_secret(SecretId::RecordingPassword, secret).await
}

/// Keeps the API key of the AI chat profile `profile`, replacing the previous value.
pub async fn store_ai_api_key(
    profile: &korterm_ai::Profile,
    secret: &str,
) -> Result<(), KeyringError> {
    store_secret(
        SecretId::AiApiKey {
            profile: &ai_credential_id(profile),
        },
        secret,
    )
    .await
}

async fn store_secret(id: SecretId<'_>, secret: &str) -> Result<(), KeyringError> {
    let extra = id.extra_attributes()?;
    let refs: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (*k, v.as_str())).collect();
    store_handle()
        .store_scoped(id.kind(), &refs, &id.label(), secret)
        .await
}

pub async fn remove(host: &str) -> Result<(), KeyringError> {
    remove_secret(SecretId::Password { host }).await
}

pub async fn remove_identity_passphrase(
    host: &str,
    identity_file: &std::path::Path,
) -> Result<(), KeyringError> {
    remove_secret(SecretId::IdentityPassphrase {
        host,
        identity_file,
    })
    .await
}

/// Removes only the shared recording-viewing secret, never SSH credentials.
pub async fn remove_recording_password() -> Result<(), KeyringError> {
    remove_secret(SecretId::RecordingPassword).await
}

/// Removes the API key of the AI chat profile `profile`, never SSH credentials.
pub async fn remove_ai_api_key(profile: &korterm_ai::Profile) -> Result<(), KeyringError> {
    remove_secret(SecretId::AiApiKey {
        profile: &ai_credential_id(profile),
    })
    .await
}

async fn remove_secret(id: SecretId<'_>) -> Result<(), KeyringError> {
    let extra = id.extra_attributes()?;
    let refs: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (*k, v.as_str())).collect();
    store_handle().remove_scoped(id.kind(), &refs).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::glib;
    use std::collections::HashMap;

    #[test]
    fn password_kinds_use_disjoint_attributes() {
        let password = SecretId::Password { host: "web-1" }.attributes().unwrap();
        assert_eq!(password.len(), 3);
        assert_eq!(password["application"], "korterm");
        assert_eq!(password["kind"], "ssh-password");
        assert_eq!(password["host"], "web-1");

        let passphrase = SecretId::IdentityPassphrase {
            host: "web-1",
            identity_file: std::path::Path::new("/home/me/.ssh/id_ed25519"),
        }
        .attributes()
        .unwrap();
        assert_eq!(passphrase.len(), 4);
        assert_eq!(passphrase["kind"], "ssh-identity-passphrase");
        assert_eq!(passphrase["identity-file"], "/home/me/.ssh/id_ed25519");

        let recording = SecretId::RecordingPassword.attributes().unwrap();
        assert_eq!(recording.len(), 2);
        assert_eq!(recording["application"], "korterm");
        assert_eq!(recording["kind"], "recording-password");

        let ai = SecretId::AiApiKey { profile: "openai" }
            .attributes()
            .unwrap();
        assert_eq!(ai.len(), 3);
        assert_eq!(ai["application"], "korterm");
        assert_eq!(ai["kind"], "ai-api-key-v2");
        assert_eq!(ai["ai-profile"], "openai");

        assert_ne!(password, passphrase);
        assert_ne!(password, recording);
        assert_ne!(passphrase, recording);
        assert_ne!(ai, password);
        assert_ne!(ai, recording);
    }

    fn ai_profile(endpoint: &str) -> korterm_ai::Profile {
        korterm_ai::Profile {
            id: "same-profile".into(),
            name: "Name".into(),
            provider: korterm_ai::ProviderKind::OpenAi,
            endpoint: endpoint.into(),
            model: "model".into(),
            search_adapter: Default::default(),
            ssh_proxy: None,
            ignore_tls_verify: false,
        }
    }

    #[test]
    fn ai_credentials_bind_destination_provider_and_route_not_display_fields() {
        let a = ai_profile("https://a.invalid/v1");
        let id = ai_credential_id(&a);
        assert_ne!(id, a.id);
        let mut b = a.clone();
        b.endpoint = "https://b.invalid/v1".into();
        assert_ne!(id, ai_credential_id(&b));
        b = a.clone();
        b.provider = korterm_ai::ProviderKind::Mock;
        assert_ne!(id, ai_credential_id(&b));
        b = a.clone();
        b.ssh_proxy = Some("other-route".into());
        assert_ne!(id, ai_credential_id(&b));
        b = a.clone();
        b.endpoint.push('/');
        b.name = "Renamed".into();
        b.model = "other-model".into();
        assert_eq!(id, ai_credential_id(&b));
        b.id.push('2');
        assert_ne!(id, ai_credential_id(&b));
    }

    #[test]
    fn ai_memory_keys_and_late_store_do_not_cross_destinations() {
        let a = ai_profile("https://a.invalid/v1");
        let mut b = a.clone();
        b.endpoint = "https://b.invalid/v1".into();
        let mut keys = HashMap::new();
        keys.insert(a.id.clone(), Zeroizing::new("legacy-test-key".to_string()));
        assert!(!keys.contains_key(&ai_credential_id(&a)));
        // A save finishing after the UI has switched to B retains its A snapshot.
        keys.insert(
            ai_credential_id(&a),
            Zeroizing::new("test-key-a".to_string()),
        );
        assert!(!keys.contains_key(&ai_credential_id(&b)));
        assert!(keys[&ai_credential_id(&a)].as_str() == "test-key-a");
        keys.remove(&ai_credential_id(&a));
        assert!(!keys.contains_key(&ai_credential_id(&a)));
        assert!(keys.contains_key(&a.id));
        let attrs = SecretId::AiApiKey {
            profile: &ai_credential_id(&a),
        }
        .attributes()
        .unwrap();
        assert_eq!(attrs["kind"], "ai-api-key-v2");
        assert_eq!(attrs["ai-profile"], ai_credential_id(&a));
    }

    /// Opt in with `timeout --kill-after=2s 45s cargo test -p korterm-ui
    /// keyring::tests::live_ai_api_key_roundtrip -- --ignored --exact --nocapture`.
    /// Uses only a synthetic destination; never loads configs or calls an AI endpoint.
    /// An external timeout can interrupt cleanup, leaving only this uniquely named test item.
    #[test]
    #[ignore = "requires a real, unlocked Secret Service on the session D-Bus"]
    fn live_ai_api_key_roundtrip() {
        const CHILD_PROFILE: &str = "KORTERM_KEYRING_LIVE_CHILD_PROFILE";
        const TEST_NAME: &str = "keyring::tests::live_ai_api_key_roundtrip";
        let mut profile = ai_profile("https://keyring-live-test.invalid/v1");
        let secret = Zeroizing::new("korterm-live-test-not-an-api-key".to_string());
        let context = glib::MainContext::new();

        // The child only looks up the parent's synthetic destination; it never removes items.
        if let Ok(id) = std::env::var(CHILD_PROFILE) {
            let suffix = id.strip_prefix("korterm-keyring-live-").unwrap_or("");
            let parts: Vec<_> = suffix.split('-').collect();
            assert!(
                parts.len() == 2
                    && parts
                        .iter()
                        .all(|part| !part.is_empty()
                            && part.bytes().all(|byte| byte.is_ascii_digit())),
                "invalid live-test profile identifier"
            );
            profile.id = id;
            let matches = context.block_on(async {
                lookup_ai_api_key(&profile)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|value| value.as_str() == secret.as_str())
            });
            assert!(
                matches,
                "fresh-process lookup failed or returned a different key"
            );
            return;
        }

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock before Unix epoch")
            .as_nanos();
        profile.id = format!("korterm-keyring-live-{}-{timestamp}", std::process::id());
        // Print only the synthetic profile so an interrupted run's item can be identified.
        eprintln!("Secret Service live-test profile: {}", profile.id);
        let (stored, matched, persisted, removed, absent) = context.block_on(async {
            let stored = store_ai_api_key(&profile, secret.as_str()).await.is_ok();
            let matched = if stored {
                lookup_ai_api_key(&profile)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|value| value.as_str() == secret.as_str())
            } else {
                false
            };
            let persisted = stored
                && std::env::current_exe().ok().is_some_and(|exe| {
                    std::process::Command::new("timeout")
                        .args(["--kill-after=2s", "15s"])
                        .arg(exe)
                        .args([TEST_NAME, "--ignored", "--exact"])
                        .env(CHILD_PROFILE, &profile.id)
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status()
                        .is_ok_and(|status| status.success())
                });
            // Always attempt scoped cleanup, even after a failed store or lookup.
            let removed = remove_ai_api_key(&profile).await.is_ok();
            let absent = matches!(lookup_ai_api_key(&profile).await, Ok(None));
            (stored, matched, persisted, removed, absent)
        });
        assert!(removed, "test-profile cleanup failed");
        assert!(absent, "test-profile absence could not be confirmed");
        assert!(stored, "Secret Service store failed");
        assert!(
            matched,
            "Secret Service lookup failed or returned a different key"
        );
        assert!(
            persisted,
            "fresh-process lookup failed (requires GNU timeout)"
        );
    }
}
