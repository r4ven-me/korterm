//! User-managed prompts for the terminal selection menu. They prepare a reviewable draft and
//! never send or execute anything by themselves.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Hard UI bound: keeps context menus and registered window actions finite.
pub const MAX_PROMPTS: usize = 16;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Prompt {
    pub id: String,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Library {
    pub prompts: Vec<Prompt>,
}

impl Default for Library {
    fn default() -> Self {
        Self::defaults(false)
    }
}

impl Library {
    pub fn defaults(russian: bool) -> Self {
        let pairs = if russian {
            [
                (
                    "explain",
                    "Объяснить выделение",
                    "Кратко объясни следующий фрагмент из моего терминала. Поясни, что означает каждая важная строка.",
                ),
                (
                    "find-error",
                    "Найти причину ошибки",
                    "Изучи этот фрагмент из моего терминала и найди в нём причину ошибки. Процитируй точные строки, которые показывают первопричину, и отличи её от последствий.",
                ),
                (
                    "summary",
                    "Краткая сводка выделения",
                    "Сделай сводку ключевых событий и предупреждений этого фрагмента терминала. Сохрани порядок событий.",
                ),
            ]
        } else {
            [
                (
                    "explain",
                    "Explain selection",
                    "Briefly explain the following fragment from my terminal. Point out what each important line means.",
                ),
                (
                    "find-error",
                    "Find the cause of the error",
                    "Look at this fragment from my terminal and find the cause of the error. Quote the exact lines that show the root cause and distinguish it from the consequences.",
                ),
                (
                    "summary",
                    "Summarize the selection",
                    "Summarize the key events and warnings of this terminal fragment. Keep the order of events.",
                ),
            ]
        };
        Self {
            prompts: pairs
                .into_iter()
                .map(|(id, title, text)| Prompt {
                    id: id.to_string(),
                    title: title.to_string(),
                    text: text.to_string(),
                })
                .collect(),
        }
    }

    pub fn load(path: &Path, russian: bool) -> Result<Self, Error> {
        let source = match fs::read_to_string(path) {
            Ok(source) => source,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::defaults(russian))
            }
            Err(err) => return Err(Error::Io(err)),
        };
        let mut library: Self = serde_yaml_ng::from_str(&source).map_err(Error::Parse)?;
        library.normalize();
        Ok(library)
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let mut library = self.clone();
        library.normalize();
        let source = serde_yaml_ng::to_string(&library).map_err(Error::Parse)?;
        Ok(korterm_core::files::write_private(path, &source)?)
    }

    pub fn add(&mut self) -> usize {
        let mut number = self.prompts.len() + 1;
        let id = loop {
            let candidate = format!("prompt-{number}");
            if self.prompts.iter().all(|prompt| prompt.id != candidate) {
                break candidate;
            }
            number += 1;
        };
        self.prompts.push(Prompt {
            id,
            title: format!("Prompt {number}"),
            text: String::new(),
        });
        self.prompts.len() - 1
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.prompts.len() {
            self.prompts.remove(index);
        }
    }

    fn normalize(&mut self) {
        self.prompts.truncate(MAX_PROMPTS);
        let mut used = std::collections::HashSet::new();
        self.prompts.retain(|prompt| {
            !prompt.id.trim().is_empty()
                && !prompt.title.trim().is_empty()
                && !prompt.text.trim().is_empty()
                && used.insert(prompt.id.clone())
        });
    }
}

pub fn default_path(config_dir: &Path) -> PathBuf {
    config_dir.join("ai-prompts.yaml")
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Parse(serde_yaml_ng::Error),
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
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_localized_and_unique() {
        let english = Library::defaults(false);
        let russian = Library::defaults(true);
        assert_eq!(english.prompts.len(), 3);
        assert_eq!(russian.prompts.len(), 3);
        for prompt in &english.prompts {
            assert!(!prompt.title.is_empty() && !prompt.text.is_empty());
            assert_eq!(
                english
                    .prompts
                    .iter()
                    .filter(|other| other.id == prompt.id)
                    .count(),
                1
            );
        }
        assert_ne!(english.prompts[0].title, russian.prompts[0].title);
    }

    #[test]
    fn library_round_trips_and_normalizes_invalid_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai-prompts.yaml");
        let mut library = Library::defaults(false);
        let added = library.add();
        library.prompts[added].title = "Inspect permissions".to_string();
        library.prompts[added].text = "Explain these permissions.".to_string();
        library.save(&path).unwrap();
        assert_eq!(Library::load(&path, false).unwrap(), library);

        library.prompts.push(library.prompts[0].clone());
        library.prompts.push(Prompt::default());
        library.save(&path).unwrap();
        assert_eq!(Library::load(&path, false).unwrap().prompts.len(), 4);
    }
}
