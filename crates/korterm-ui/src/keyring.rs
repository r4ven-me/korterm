//! A small client of the freedesktop Secret Service (GNOME Keyring, KWallet and the others that
//! speak it), over the session bus with `gio`. It keeps the passwords of SSH hosts as items
//! with the attributes `application=korterm`, `kind=ssh-password` and `host=<name>`.
//!
//! Everything is asynchronous and meant for the main loop (`glib::spawn_future_local`). The
//! session with the service is the "plain" one, which is safe on the local bus: the secret
//! crosses a socket only the user can reach. The passwords are held in `Zeroizing` buffers while
//! this code has them; D-Bus messages and the service's own memory are out of its reach.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use gtk4::gio::{self, prelude::*};
use gtk4::glib::{self, variant::ObjectPath, Variant};
use zeroize::Zeroizing;

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_IFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM_IFACE: &str = "org.freedesktop.Secret.Item";
const PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";
const SESSION_IFACE: &str = "org.freedesktop.Secret.Session";
/// How long a call may take, in milliseconds. An unlock prompt is not a call: it is waited for
/// separately, for as long as `PROMPT_WAIT` allows.
const CALL_TIMEOUT_MS: i32 = 30_000;
const PROMPT_WAIT: Duration = Duration::from_secs(120);
const PROMPT_STEP: Duration = Duration::from_millis(200);
/// "No object", which the service answers where there is no prompt or no collection.
const NONE_PATH: &str = "/";

#[derive(Debug)]
pub enum KeyringError {
    /// There is no keyring to talk to: no session bus, no service, no default collection.
    Unavailable(String),
    /// There is one, and it refused or failed.
    Failed(String),
}

impl KeyringError {
    pub fn is_unavailable(&self) -> bool {
        matches!(self, KeyringError::Unavailable(_))
    }
}

impl fmt::Display for KeyringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyringError::Unavailable(why) => write!(
                f,
                "{} ({why})",
                crate::i18n::text("no keyring is available", "хранилище ключей недоступно")
            ),
            KeyringError::Failed(why) => write!(
                f,
                "{}: {why}",
                crate::i18n::text("the keyring failed", "ошибка хранилища ключей")
            ),
        }
    }
}

/// A D-Bus error that says the service is not there, as opposed to one it raised itself.
fn classify(err: &glib::Error) -> KeyringError {
    let text = err.message().to_string();
    let missing = err.matches(gio::DBusError::ServiceUnknown)
        || err.matches(gio::DBusError::NameHasNoOwner)
        || text.contains("ServiceUnknown")
        || text.contains("NameHasNoOwner")
        || text.contains("not provided by any .service");
    if missing {
        KeyringError::Unavailable(text)
    } else {
        KeyringError::Failed(text)
    }
}

/// A connection to the service, with the session and the collection the items live in.
struct Link {
    bus: gio::DBusConnection,
    session: ObjectPath,
    collection: String,
}

async fn call(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<Variant>,
    reply: &str,
) -> Result<Variant, KeyringError> {
    let reply_type = glib::VariantTy::new(reply).map_err(|err| {
        KeyringError::Failed(if crate::i18n::is_russian() {
            format!("некорректный тип ответа {reply}: {err}")
        } else {
            format!("bad reply type {reply}: {err}")
        })
    })?;
    bus.call_future(
        Some(SERVICE),
        path,
        interface,
        method,
        parameters.as_ref(),
        Some(reply_type),
        gio::DBusCallFlags::NONE,
        CALL_TIMEOUT_MS,
    )
    .await
    .map_err(|err| classify(&err))
}

fn object_path(text: &str) -> Result<ObjectPath, KeyringError> {
    ObjectPath::try_from(text.to_string()).map_err(|_| {
        KeyringError::Failed(if crate::i18n::is_russian() {
            format!("служба прислала некорректный путь объекта: {text}")
        } else {
            format!("the service sent a bad object path: {text}")
        })
    })
}

fn path_at(reply: &Variant, index: usize) -> String {
    reply
        .child_value(index)
        .str()
        .unwrap_or(NONE_PATH)
        .to_string()
}

/// Waits for the user to finish a prompt of the service (typically "unlock the keyring").
async fn run_prompt(bus: &gio::DBusConnection, prompt: &str) -> Result<(), KeyringError> {
    // `Some(true)` once the prompt was dismissed, `Some(false)` once it was accepted.
    let outcome: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
    let subscription = {
        let outcome = Rc::clone(&outcome);
        bus.subscribe_to_signal(
            None,
            Some(PROMPT_IFACE),
            Some("Completed"),
            Some(prompt),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let dismissed = signal
                    .parameters
                    .child_value(0)
                    .get::<bool>()
                    .unwrap_or(true);
                outcome.set(Some(dismissed));
            },
        )
    };
    call(
        bus,
        prompt,
        PROMPT_IFACE,
        "Prompt",
        Some(("",).to_variant()),
        "()",
    )
    .await?;
    let mut waited = Duration::ZERO;
    while outcome.get().is_none() && waited < PROMPT_WAIT {
        glib::timeout_future(PROMPT_STEP).await;
        waited += PROMPT_STEP;
    }
    drop(subscription);
    match outcome.get() {
        Some(false) => Ok(()),
        Some(true) => Err(KeyringError::Failed(
            crate::i18n::text("the prompt was dismissed", "запрос был отклонён").into(),
        )),
        None => Err(KeyringError::Failed(
            crate::i18n::text("the prompt timed out", "время ожидания запроса истекло").into(),
        )),
    }
}

/// Unlocks the collection if it is locked.
async fn unlock(bus: &gio::DBusConnection, collection: &str) -> Result<(), KeyringError> {
    let locked = call(
        bus,
        collection,
        PROPERTIES_IFACE,
        "Get",
        Some((COLLECTION_IFACE, "Locked").to_variant()),
        "(v)",
    )
    .await?
    .child_value(0)
    .as_variant()
    .and_then(|v| v.get::<bool>())
    .unwrap_or(false);
    if !locked {
        return Ok(());
    }
    let reply = call(
        bus,
        SERVICE_PATH,
        SERVICE_IFACE,
        "Unlock",
        Some((vec![object_path(collection)?],).to_variant()),
        "(aoo)",
    )
    .await?;
    let prompt = path_at(&reply, 1);
    if prompt != NONE_PATH {
        run_prompt(bus, &prompt).await?;
    }
    Ok(())
}

async fn open() -> Result<Link, KeyringError> {
    let bus = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|err| KeyringError::Unavailable(err.message().to_string()))?;
    let reply = call(
        &bus,
        SERVICE_PATH,
        SERVICE_IFACE,
        "OpenSession",
        Some(Variant::tuple_from_iter([
            "plain".to_variant(),
            Variant::from_variant(&"".to_variant()),
        ])),
        "(vo)",
    )
    .await?;
    let session = object_path(&path_at(&reply, 1))?;
    let reply = call(
        &bus,
        SERVICE_PATH,
        SERVICE_IFACE,
        "ReadAlias",
        Some(("default",).to_variant()),
        "(o)",
    )
    .await?;
    let collection = path_at(&reply, 0);
    if collection == NONE_PATH {
        return Err(KeyringError::Unavailable(
            crate::i18n::text(
                "there is no default keyring",
                "хранилище ключей по умолчанию отсутствует",
            )
            .into(),
        ));
    }
    unlock(&bus, &collection).await?;
    Ok(Link {
        bus,
        session,
        collection,
    })
}

impl Link {
    /// Ends the session with the service, so that they do not pile up there, one for each call.
    async fn close(self) {
        let _ = call(
            &self.bus,
            self.session.as_str(),
            SESSION_IFACE,
            "Close",
            None,
            "()",
        )
        .await;
    }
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
    fn attributes(self) -> Result<HashMap<String, String>, KeyringError> {
        let mut attributes = HashMap::from([
            ("application".to_string(), "korterm".to_string()),
            (
                "kind".to_string(),
                match self {
                    Self::Password { .. } => "ssh-password",
                    Self::IdentityPassphrase { .. } => "ssh-identity-passphrase",
                    Self::RecordingPassword => "recording-password",
                    Self::AiApiKey { .. } => "ai-api-key-v2",
                    Self::SearchApiKey { .. } => "ai-search-api-key-v3",
                    Self::LegacySearchApiKey => "ai-search-api-key",
                }
                .to_string(),
            ),
        ]);
        match self {
            Self::Password { host } => {
                attributes.insert("host".into(), host.to_string());
            }
            Self::IdentityPassphrase {
                host,
                identity_file,
            } => {
                attributes.insert("host".into(), host.to_string());
                let path = identity_file.to_str().ok_or_else(|| {
                    KeyringError::Failed(
                        crate::i18n::text(
                            "the identity file path is not valid UTF-8",
                            "путь к файлу ключа не является допустимым UTF-8",
                        )
                        .into(),
                    )
                })?;
                attributes.insert("identity-file".into(), path.to_string());
            }
            Self::RecordingPassword | Self::LegacySearchApiKey => {}
            Self::SearchApiKey { backend, endpoint } => {
                attributes.insert("search-backend".into(), backend.to_string());
                attributes.insert("search-endpoint".into(), endpoint.to_string());
            }
            Self::AiApiKey { profile } => {
                attributes.insert("ai-profile".into(), profile.to_string());
            }
        }
        Ok(attributes)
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

async fn search(link: &Link, id: SecretId<'_>) -> Result<Vec<String>, KeyringError> {
    let reply = call(
        &link.bus,
        &link.collection,
        COLLECTION_IFACE,
        "SearchItems",
        Some((id.attributes()?,).to_variant()),
        "(ao)",
    )
    .await?;
    let items = reply.child_value(0);
    Ok((0..items.n_children())
        .filter_map(|i| items.child_value(i).str().map(str::to_string))
        .collect())
}

pub async fn available() -> Result<(), KeyringError> {
    let link = open().await?;
    link.close().await;
    Ok(())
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
    let link = open().await?;
    let found = lookup_in(&link, id).await;
    link.close().await;
    found
}

async fn lookup_in(
    link: &Link,
    id: SecretId<'_>,
) -> Result<Option<Zeroizing<String>>, KeyringError> {
    let Some(item) = search(link, id).await?.into_iter().next() else {
        return Ok(None);
    };
    let reply = call(
        &link.bus,
        &item,
        ITEM_IFACE,
        "GetSecret",
        Some((link.session.clone(),).to_variant()),
        "((oayays))",
    )
    .await?;
    let value: Zeroizing<Vec<u8>> = Zeroizing::new(
        reply
            .child_value(0)
            .child_value(2)
            .get()
            .unwrap_or_default(),
    );
    Ok(Some(Zeroizing::new(
        String::from_utf8_lossy(&value).into_owned(),
    )))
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
    let link = open().await?;
    let stored = store_in(&link, id, secret).await;
    link.close().await;
    stored
}

async fn store_in(link: &Link, id: SecretId<'_>, secret: &str) -> Result<(), KeyringError> {
    let mut properties: HashMap<String, Variant> = HashMap::new();
    properties.insert(
        "org.freedesktop.Secret.Item.Label".into(),
        id.label().to_variant(),
    );
    properties.insert(
        "org.freedesktop.Secret.Item.Attributes".into(),
        id.attributes()?.to_variant(),
    );
    let value = Zeroizing::new(secret.as_bytes().to_vec());
    let secret = Variant::tuple_from_iter([
        link.session.to_variant(),
        Vec::<u8>::new().to_variant(),
        value.to_vec().to_variant(),
        "text/plain".to_variant(),
    ]);
    let reply = call(
        &link.bus,
        &link.collection,
        COLLECTION_IFACE,
        "CreateItem",
        Some(Variant::tuple_from_iter([
            properties.to_variant(),
            secret,
            true.to_variant(),
        ])),
        "(oo)",
    )
    .await?;
    let prompt = path_at(&reply, 1);
    if prompt != NONE_PATH {
        run_prompt(&link.bus, &prompt).await?;
    }
    Ok(())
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
    let link = open().await?;
    let removed = remove_in(&link, id).await;
    link.close().await;
    removed
}

async fn remove_in(link: &Link, id: SecretId<'_>) -> Result<(), KeyringError> {
    for item in search(link, id).await? {
        let reply = call(&link.bus, &item, ITEM_IFACE, "Delete", None, "(o)").await?;
        let prompt = path_at(&reply, 0);
        if prompt != NONE_PATH {
            run_prompt(&link.bus, &prompt).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_missing_service_is_told_from_a_failing_one() {
        let missing = glib::Error::new(
            gio::DBusError::ServiceUnknown,
            "The name org.freedesktop.secrets was not provided by any .service files",
        );
        assert!(classify(&missing).is_unavailable());
        let refused = glib::Error::new(gio::DBusError::AccessDenied, "denied");
        assert!(!classify(&refused).is_unavailable());
    }

    #[test]
    fn object_paths_are_checked() {
        assert!(object_path("/org/freedesktop/secrets/aliases/default").is_ok());
        assert!(object_path("not a path").is_err());
    }
}
