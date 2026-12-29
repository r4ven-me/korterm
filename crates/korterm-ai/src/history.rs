//! Persistent AI conversations. The UI owns live terminal bindings; this module stores only a
//! descriptive snapshot, so a conversation loaded after restart is archived until the user
//! explicitly binds it to a live pane.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::Role;

const VERSION: u32 = 1;
const MAX_COMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DECOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub title: String,
    /// Empty when terminal-fragment persistence is disabled.
    pub text: String,
}

/// A `run_command` request rendered as a command card in the transcript. Stores only the
/// model's requested command and the single-line outcome summary — never user-edited
/// command text or captured terminal output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCommand {
    pub command: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_command: Option<ToolCommand>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    /// Human-readable snapshot, never used to authorize access to a live terminal.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub binding: Binding,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub turns: Vec<Turn>,
}

impl Conversation {
    pub fn new(title: impl Into<String>, binding: Binding) -> Self {
        let now = unix_time();
        Self {
            id: new_id(now),
            title: title.into(),
            binding,
            created_at: now,
            updated_at: now,
            turns: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    version: u32,
    /// Whether terminal attachment bodies are included when saving. Message text is always kept.
    #[serde(default = "default_save_attachments")]
    pub save_attachments: bool,
    #[serde(default)]
    pub conversations: Vec<Conversation>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            version: VERSION,
            save_attachments: true,
            conversations: Vec::new(),
        }
    }
}

impl History {
    /// Removes old conversations while preserving conversations currently used by the UI.
    /// A zero retention period disables automatic cleanup.
    pub fn purge_older_than(&mut self, days: u32, keep_ids: &std::collections::HashSet<String>) {
        self.purge_older_than_at(days, keep_ids, unix_time());
    }

    /// Removes old conversations using an explicit timestamp for deterministic callers and tests.
    pub fn purge_older_than_at(
        &mut self,
        days: u32,
        keep_ids: &std::collections::HashSet<String>,
        now: u64,
    ) {
        if days == 0 {
            return;
        }
        let cutoff = now.saturating_sub(u64::from(days) * 86_400);
        self.conversations.retain(|conversation| {
            keep_ids.contains(&conversation.id) || conversation.updated_at >= cutoff
        });
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err),
        };
        if file.metadata()?.len() > MAX_COMPRESSED_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "AI history is too large",
            ));
        }
        let decoder = zstd::Decoder::new(file)?;
        let mut bytes = Vec::new();
        decoder
            .take(MAX_DECOMPRESSED_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_DECOMPRESSED_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "decompressed AI history is too large",
            ));
        }
        let history: Self = serde_json::from_slice(&bytes)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        if history.version != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported AI history version {}", history.version),
            ));
        }
        Ok(history)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.save_with_limits(path, MAX_COMPRESSED_BYTES, MAX_DECOMPRESSED_BYTES)
    }

    fn save_with_limits(
        &self,
        path: &Path,
        compressed_limit: u64,
        json_limit: u64,
    ) -> io::Result<()> {
        // Large attachments must not stop the conversations from being saved: when the full
        // history is over a limit, retry once without the attachment bodies (titles stay).
        let compressed = match self.encode(compressed_limit, json_limit, self.save_attachments) {
            Err(err) if self.save_attachments && err.kind() == io::ErrorKind::InvalidData => {
                self.encode(compressed_limit, json_limit, false)?
            }
            other => other?,
        };
        korterm_core::files::write_private_bytes(path, &compressed)
    }

    fn encode(
        &self,
        compressed_limit: u64,
        json_limit: u64,
        attachment_text: bool,
    ) -> io::Result<Vec<u8>> {
        let compressed = BoundedWriter::new(Vec::new(), compressed_limit);
        let encoder = zstd::Encoder::new(compressed, 3)?;
        let mut json = BoundedWriter::new(encoder, json_limit);
        write_stored_history_with(self, &mut json, attachment_text)?;
        Ok(json.inner.finish()?.inner)
    }
}

// Both layers reject a write before forwarding bytes beyond their inclusive limit.
struct BoundedWriter<W> {
    inner: W,
    remaining: u64,
}

impl<W> BoundedWriter<W> {
    fn new(inner: W, remaining: u64) -> Self {
        Self { inner, remaining }
    }
}

impl<W: Write> Write for BoundedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "AI history is too large",
            ));
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

// Lazy borrowed views avoid cloning live history (including excluded attachment bodies).
#[cfg(test)]
fn write_stored_history(history: &History, writer: impl Write) -> io::Result<()> {
    write_stored_history_with(history, writer, history.save_attachments)
}

fn write_stored_history_with(
    history: &History,
    writer: impl Write,
    attachment_text: bool,
) -> io::Result<()> {
    #[derive(Serialize)]
    struct StoredHistory<T> {
        version: u32,
        save_attachments: bool,
        conversations: T,
    }
    #[derive(Serialize)]
    struct StoredConversation<'a, T> {
        id: &'a str,
        title: &'a str,
        binding: &'a Binding,
        created_at: u64,
        updated_at: u64,
        turns: T,
    }
    #[derive(Serialize)]
    struct StoredTurn<'a, T> {
        role: &'a Role,
        content: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        attachments: Option<T>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tool_command: Option<&'a ToolCommand>,
    }
    #[derive(Serialize)]
    struct StoredAttachment<'a> {
        title: &'a str,
        text: &'a str,
    }
    struct Sequence<I>(I);
    impl<I> Serialize for Sequence<I>
    where
        I: Iterator + Clone,
        I::Item: Serialize,
    {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_seq(self.0.clone())
        }
    }

    let conversations = history.conversations.iter().map(|conversation| {
        let turns = conversation.turns.iter().map(|turn| StoredTurn {
            role: &turn.role,
            content: &turn.content,
            attachments: (!turn.attachments.is_empty()).then(|| {
                Sequence(turn.attachments.iter().map(|attachment| StoredAttachment {
                    title: &attachment.title,
                    text: if attachment_text {
                        &attachment.text
                    } else {
                        ""
                    },
                }))
            }),
            tool_command: turn.tool_command.as_ref(),
        });
        StoredConversation {
            id: &conversation.id,
            title: &conversation.title,
            binding: &conversation.binding,
            created_at: conversation.created_at,
            updated_at: conversation.updated_at,
            turns: Sequence(turns),
        }
    });
    serde_json::to_writer(
        writer,
        &StoredHistory {
            version: history.version,
            save_attachments: history.save_attachments,
            conversations: Sequence(conversations),
        },
    )
    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn default_save_attachments() -> bool {
    true
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn new_id(now: u64) -> String {
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("chat-{now:x}-{sequence:x}-{:x}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn conversation() -> Conversation {
        let mut conversation = Conversation::new(
            "Deploy",
            Binding {
                label: "root@example · /srv/app".to_string(),
                ssh_host: Some("example".to_string()),
                working_directory: Some(PathBuf::from("/srv/app")),
            },
        );
        conversation.turns.push(Turn {
            role: Role::User,
            content: "What failed?".to_string(),
            attachments: vec![Attachment {
                title: "Visible area".to_string(),
                text: "compiler output".repeat(100),
            }],
            tool_command: None,
        });
        conversation
    }

    #[test]
    fn compressed_history_round_trips_in_a_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai-history.json.zst");
        let mut history = History::default();
        history.conversations.push(conversation());
        history.save(&path).unwrap();

        assert_eq!(History::load(&path).unwrap(), history);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(fs::metadata(&path).unwrap().len() < 1_000);
    }

    #[test]
    fn attachment_persistence_can_be_disabled_without_mutating_live_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai-history.json.zst");
        let mut history = History {
            save_attachments: false,
            ..History::default()
        };
        history.conversations.push(conversation());
        history.save(&path).unwrap();

        assert!(!history.conversations[0].turns[0].attachments[0]
            .text
            .is_empty());
        let loaded = History::load(&path).unwrap();
        assert!(loaded.conversations[0].turns[0].attachments[0]
            .text
            .is_empty());
        assert_eq!(
            loaded.conversations[0].turns[0].attachments[0].title,
            "Visible area"
        );
    }

    #[test]
    fn save_limits_are_inclusive_and_rejection_preserves_private_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.zst");
        let mut history = History::default();
        history.conversations.push(conversation());
        // Without attachment bodies there is nothing to drop, so the limits must reject.
        history.conversations[0].turns[0].attachments.clear();
        let json = serde_json::to_vec(&history).unwrap();
        let mut streamed = Vec::new();
        write_stored_history(&history, &mut streamed).unwrap();
        assert_eq!(streamed, json);
        let json_len = json.len() as u64;

        history.save_with_limits(&path, 4096, json_len).unwrap();
        let original = fs::read(&path).unwrap();
        let compressed_len = original.len() as u64;
        history
            .save_with_limits(&path, compressed_len, json_len)
            .unwrap();
        assert_eq!(History::load(&path).unwrap(), history);

        for (compressed_limit, json_limit) in [
            (compressed_len, json_len - 1),
            (compressed_len - 1, json_len),
            (0, json_len),
            (compressed_len, 0),
        ] {
            let err = history
                .save_with_limits(&path, compressed_limit, json_limit)
                .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(History::load(&path).unwrap(), history);
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        let missing = dir.path().join("missing.zst");
        assert!(history.save_with_limits(&missing, 0, json_len).is_err());
        assert!(!missing.exists());
    }

    #[test]
    fn oversized_history_is_saved_without_attachment_bodies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.zst");
        let mut history = History::default();
        history.conversations.push(conversation());
        let mut expected = history.clone();
        expected.conversations[0].turns[0].attachments[0]
            .text
            .clear();
        let limit = serde_json::to_vec(&history).unwrap().len() as u64 - 1;

        history.save_with_limits(&path, 4096, limit).unwrap();

        assert_eq!(History::load(&path).unwrap(), expected);
        assert!(!history.conversations[0].turns[0].attachments[0]
            .text
            .is_empty());
    }

    #[test]
    fn save_limit_counts_filtered_attachment_json_and_escaping() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.zst");
        let mut history = History {
            save_attachments: false,
            ..History::default()
        };
        history.conversations.push(conversation());
        history.conversations[0].turns[0].content = "\"\\\n\t".repeat(20);
        let mut expected = history.clone();
        expected.conversations[0].turns[0].attachments[0]
            .text
            .clear();
        let json = serde_json::to_vec(&expected).unwrap();
        let mut streamed = Vec::new();
        write_stored_history(&history, &mut streamed).unwrap();
        assert_eq!(streamed, json);
        history
            .save_with_limits(&path, 4096, json.len() as u64)
            .unwrap();
        assert_eq!(History::load(&path).unwrap(), expected);
        assert!(!history.conversations[0].turns[0].attachments[0]
            .text
            .is_empty());
        assert!(history
            .save_with_limits(&path, 4096, json.len() as u64 - 1)
            .is_err());
        assert_eq!(History::load(&path).unwrap(), expected);
    }

    #[test]
    fn missing_history_is_empty_and_ids_are_unique() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::load(&dir.path().join("missing.zst")).unwrap();
        assert!(history.conversations.is_empty());
        assert_ne!(
            Conversation::new("one", Binding::default()).id,
            Conversation::new("two", Binding::default()).id
        );
    }

    #[test]
    fn retention_keeps_live_and_recent_conversations() {
        let mut history = History::default();
        let mut old = Conversation::new("old", Binding::default());
        let now = 10 * 86_400;
        old.updated_at = now - 2 * 86_400;
        let recent = Conversation::new("recent", Binding::default());
        let live = Conversation::new("live", Binding::default());
        let live_id = live.id.clone();
        history.conversations = vec![old, recent, live];
        let keep = std::collections::HashSet::from([live_id]);
        history.purge_older_than_at(1, &keep, now);
        assert_eq!(history.conversations.len(), 2);
        assert!(history
            .conversations
            .iter()
            .any(|item| item.title == "live"));
        assert!(history
            .conversations
            .iter()
            .any(|item| item.title == "recent"));
    }

    #[test]
    fn zero_retention_keeps_all_conversations() {
        let mut history = History::default();
        let mut old = Conversation::new("old", Binding::default());
        old.updated_at = 1;
        history.conversations.push(old);

        history.purge_older_than_at(0, &std::collections::HashSet::new(), 100);

        assert_eq!(history.conversations.len(), 1);
    }

    #[test]
    fn tool_command_turn_round_trips_and_loads_legacy_json_without_field() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai-history.json.zst");
        let mut history = History::default();
        let mut conv = conversation();
        conv.turns.push(Turn {
            role: Role::Tool,
            content: String::new(),
            attachments: Vec::new(),
            tool_command: Some(ToolCommand {
                command: "uname -a".to_string(),
                status: "↳ output captured (42 chars)".to_string(),
            }),
        });
        history.conversations.push(conv);
        history.save(&path).unwrap();

        let mut streamed = Vec::new();
        write_stored_history(&history, &mut streamed).unwrap();
        assert_eq!(streamed, serde_json::to_vec(&history).unwrap());
        assert_eq!(History::load(&path).unwrap(), history);

        let legacy_json = serde_json::json!({
            "version": VERSION,
            "save_attachments": true,
            "conversations": [{
                "id": "chat-legacy",
                "title": "Legacy",
                "binding": { "label": "" },
                "created_at": 1,
                "updated_at": 1,
                "turns": [{
                    "role": "user",
                    "content": "hello"
                }]
            }]
        });
        let loaded: History = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(loaded.conversations[0].turns[0].tool_command, None);
    }
}
