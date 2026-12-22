//! Quick commands for KorTerm: named pieces of text that a button of the bar types into the
//! focused pane. Stored in `quick-commands.yaml`. No GUI code.
//!
//! The text is sent as it was written. A text that ends with a line break runs; one that does
//! not is only typed, and Enter is left to the user.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "quick-commands.yaml";

/// Longest name, in characters.
pub const NAME_MAX: usize = 64;
/// Longest text, in bytes.
pub const TEXT_MAX: usize = 64 * 1024;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Parse(String),
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Parse(e) => write!(f, "cannot parse quick commands: {e}"),
            Error::Invalid(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Command {
    pub name: String,
    pub text: String,
    /// Optional icon name for this command.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Ask before sending.
    #[serde(skip_serializing_if = "is_false")]
    pub confirm: bool,
    /// Keep the command in the library at its current position, without a bar button.
    #[serde(skip_serializing_if = "is_false")]
    pub hidden_from_bar: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A group of commands represented by one top-level button on the bar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Group {
    pub name: String,
    /// Optional icon name for this group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub commands: Vec<Command>,
}

impl Group {
    pub fn validate(&self) -> Result<(), Error> {
        check_name("group", &self.name)?;
        self.commands.iter().try_for_each(Command::validate)
    }
}

fn check_name(what: &str, name: &str) -> Result<(), Error> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid(format!("a {what} needs a name")));
    }
    if name.chars().count() > NAME_MAX {
        return Err(Error::Invalid(format!(
            "the name of a {what} is at most {NAME_MAX} characters"
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(Error::Invalid(format!(
            "the name “{trimmed}” contains a control character"
        )));
    }
    Ok(())
}

impl Command {
    pub fn validate(&self) -> Result<(), Error> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("a quick command needs a name".into()));
        }
        if self.name.chars().count() > NAME_MAX {
            return Err(Error::Invalid(format!(
                "the name of a quick command is at most {NAME_MAX} characters"
            )));
        }
        if self.name.chars().any(char::is_control) {
            return Err(Error::Invalid(format!(
                "the name “{name}” contains a control character"
            )));
        }
        if self.text.is_empty() {
            return Err(Error::Invalid(format!("the command “{name}” is empty")));
        }
        if self.text.len() > TEXT_MAX {
            return Err(Error::Invalid(format!(
                "the command “{name}” is longer than {} KiB",
                TEXT_MAX / 1024
            )));
        }
        if self
            .text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(Error::Invalid(format!(
                "the command “{name}” contains a control character other than a line break or a tab"
            )));
        }
        Ok(())
    }

    /// Whether a click runs the command: its text ends with a line break.
    pub fn runs(&self) -> bool {
        split_run(&self.text).1
    }

    /// Whether sending it this way ends with Enter.
    pub fn runs_as(&self, send: Send) -> bool {
        match send {
            Send::AsWritten => self.runs(),
            Send::Run => true,
            Send::Type => false,
        }
    }
}

/// How a command is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Send {
    /// As its text says: Enter only after a final line break. What a click does.
    AsWritten,
    /// With Enter, whether or not the text ends with a line break.
    Run,
    /// Without Enter: typed, and left for the user to run.
    Type,
}

/// The text without its final line break, and whether it had one. Only one break is removed:
/// a text ending in an empty line still ends with a line break once the last one is gone.
pub fn split_run(text: &str) -> (&str, bool) {
    if let Some(body) = text.strip_suffix("\r\n") {
        (body, true)
    } else if let Some(body) = text.strip_suffix(['\n', '\r']) {
        (body, true)
    } else {
        (text, false)
    }
}

/// One top-level item on the quick-command bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Item {
    Command(Command),
    Group(Group),
}

/// The location of an existing command. Group indices are top-level item indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandLocation {
    Bar(usize),
    Group { group: usize, command: usize },
}

/// An insertion position for a command. Group indices are top-level item indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandDestination {
    Bar(usize),
    Group { group: usize, command: usize },
}

/// Commands and groups in their visual order on the bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commands {
    pub items: Vec<Item>,
}

#[derive(Serialize)]
struct V2Ref<'a> {
    version: u8,
    items: &'a [Item],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V2 {
    version: u8,
    #[serde(default)]
    items: Vec<Item>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LegacyCommands {
    commands: Vec<LegacyCommand>,
    groups: Vec<LegacyGroup>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LegacyCommand {
    name: String,
    text: String,
    icon: Option<String>,
    confirm: bool,
    group: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LegacyGroup {
    name: String,
    icon: Option<String>,
}

impl From<LegacyCommand> for Command {
    fn from(command: LegacyCommand) -> Self {
        Self {
            name: command.name,
            text: command.text,
            icon: command.icon,
            confirm: command.confirm,
            hidden_from_bar: false,
        }
    }
}

impl Serialize for Commands {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        V2Ref {
            version: 2,
            items: &self.items,
        }
        .serialize(serializer)
    }
}

impl Commands {
    /// Starter examples seeded once when no `quick-commands.yaml` exists yet: three folders of
    /// common diagnostics and three standalone commands.
    pub fn defaults(russian: bool) -> Self {
        let cmd = |name: &str, text: &str, icon: &str| Command {
            name: name.into(),
            text: text.into(),
            icon: Some(icon.into()),
            confirm: false,
            hidden_from_bar: false,
        };
        let group = |name: &str, icon: &str, commands: Vec<Command>| {
            Item::Group(Group {
                name: name.into(),
                icon: Some(icon.into()),
                commands,
            })
        };
        let items = if russian {
            vec![
                group(
                    "Система",
                    "cpu",
                    vec![
                        cmd("Диски и место", "df -hT\n", "disc"),
                        cmd("Память и нагрузка", "free -h && uptime\n", "gauge"),
                        cmd(
                            "Топ процессов",
                            "ps aux --sort=-%cpu | head -n 15\n",
                            "chart-bar",
                        ),
                    ],
                ),
                group(
                    "Сеть",
                    "network",
                    vec![
                        cmd("Открытые порты", "ss -tulnp\n", "server"),
                        cmd("IP-адреса", "ip -brief addr\n", "wifi"),
                        cmd("Проверка DNS", "getent hosts ", "search"),
                    ],
                ),
                group(
                    "Git и файлы",
                    "git-branch",
                    vec![
                        cmd(
                            "Git: статус и лог",
                            "git status -sb && git log -n 5 --oneline\n",
                            "git-commit",
                        ),
                        cmd(
                            "Крупные каталоги",
                            "du -sh -- * 2>/dev/null | sort -hr | head -n 15\n",
                            "folder",
                        ),
                        cmd("Поиск в файлах", "grep -rnI -- \"\" .", "search"),
                    ],
                ),
                Item::Command(cmd("О системе", "uname -a && id && pwd\n", "info-circle")),
                Item::Command(cmd(
                    "Свежие логи",
                    "journalctl -n 40 --no-pager\n",
                    "file-text",
                )),
                Item::Command(cmd("Очистить экран", "clear\n", "terminal-2")),
            ]
        } else {
            vec![
                group(
                    "System",
                    "cpu",
                    vec![
                        cmd("Disk usage", "df -hT\n", "disc"),
                        cmd("Memory & load", "free -h && uptime\n", "gauge"),
                        cmd(
                            "Top processes",
                            "ps aux --sort=-%cpu | head -n 15\n",
                            "chart-bar",
                        ),
                    ],
                ),
                group(
                    "Network",
                    "network",
                    vec![
                        cmd("Listening ports", "ss -tulnp\n", "server"),
                        cmd("IP addresses", "ip -brief addr\n", "wifi"),
                        cmd("DNS lookup", "getent hosts ", "search"),
                    ],
                ),
                group(
                    "Git & Files",
                    "git-branch",
                    vec![
                        cmd(
                            "Git status & log",
                            "git status -sb && git log -n 5 --oneline\n",
                            "git-commit",
                        ),
                        cmd(
                            "Largest entries",
                            "du -sh -- * 2>/dev/null | sort -hr | head -n 15\n",
                            "folder",
                        ),
                        cmd("Search in files", "grep -rnI -- \"\" .", "search"),
                    ],
                ),
                Item::Command(cmd("System info", "uname -a && id && pwd\n", "info-circle")),
                Item::Command(cmd(
                    "Recent logs",
                    "journalctl -n 40 --no-pager\n",
                    "file-text",
                )),
                Item::Command(cmd("Clear screen", "clear\n", "terminal-2")),
            ]
        };
        Self { items }
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        parse_document(text).map(|(commands, _)| commands)
    }

    /// A missing file is an empty list.
    pub fn load(path: &Path) -> Result<Self, Error> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        self.validate()?;
        let text = serde_yaml_ng::to_string(self).map_err(|e| Error::Parse(e.to_string()))?;
        Ok(korterm_core::files::write_private(path, &text)?)
    }

    pub fn validate(&self) -> Result<(), Error> {
        let mut seen = std::collections::HashSet::new();
        for item in &self.items {
            match item {
                Item::Command(command) => command.validate()?,
                Item::Group(group) => {
                    group.validate()?;
                    if !seen.insert(group.name.as_str()) {
                        return Err(Error::Invalid(format!(
                            "the group “{}” is listed twice",
                            group.name
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    /// Commands in visual order, paired with stable-for-this-snapshot locations.
    pub fn iter_commands(&self) -> impl Iterator<Item = (CommandLocation, &Command)> {
        self.items
            .iter()
            .enumerate()
            .flat_map(|(item_index, item)| {
                let commands: &[Command] = match item {
                    Item::Command(command) => std::slice::from_ref(command),
                    Item::Group(group) => &group.commands,
                };
                commands
                    .iter()
                    .enumerate()
                    .map(move |(command_index, command)| {
                        let location = match item {
                            Item::Command(_) => CommandLocation::Bar(item_index),
                            Item::Group(_) => CommandLocation::Group {
                                group: item_index,
                                command: command_index,
                            },
                        };
                        (location, command)
                    })
            })
    }

    pub fn command_at(&self, location: CommandLocation) -> Option<&Command> {
        match location {
            CommandLocation::Bar(index) => match self.items.get(index) {
                Some(Item::Command(command)) => Some(command),
                _ => None,
            },
            CommandLocation::Group { group, command } => match self.items.get(group) {
                Some(Item::Group(group)) => group.commands.get(command),
                _ => None,
            },
        }
    }

    fn command_at_mut(&mut self, location: CommandLocation) -> Result<&mut Command, Error> {
        let command = match location {
            CommandLocation::Bar(index) => match self.items.get_mut(index) {
                Some(Item::Command(command)) => Some(command),
                _ => None,
            },
            CommandLocation::Group { group, command } => match self.items.get_mut(group) {
                Some(Item::Group(group)) => group.commands.get_mut(command),
                _ => None,
            },
        };
        command.ok_or_else(command_missing)
    }

    fn validate_destination(&self, destination: CommandDestination) -> Result<(), Error> {
        let valid = match destination {
            CommandDestination::Bar(index) => index <= self.items.len(),
            CommandDestination::Group { group, command } => match self.items.get(group) {
                Some(Item::Group(group)) => command <= group.commands.len(),
                _ => false,
            },
        };
        if valid {
            Ok(())
        } else {
            Err(command_destination_missing())
        }
    }

    fn take_command(&mut self, location: CommandLocation) -> Result<Command, Error> {
        if self.command_at(location).is_none() {
            return Err(command_missing());
        }
        Ok(match location {
            CommandLocation::Bar(index) => match self.items.remove(index) {
                Item::Command(command) => command,
                Item::Group(_) => unreachable!(),
            },
            CommandLocation::Group { group, command } => match &mut self.items[group] {
                Item::Group(group) => group.commands.remove(command),
                Item::Command(_) => unreachable!(),
            },
        })
    }

    fn insert_command_unchecked(&mut self, destination: CommandDestination, command: Command) {
        match destination {
            CommandDestination::Bar(index) => self.items.insert(index, Item::Command(command)),
            CommandDestination::Group {
                group,
                command: index,
            } => match &mut self.items[group] {
                Item::Group(group) => group.commands.insert(index, command),
                Item::Command(_) => unreachable!(),
            },
        }
    }

    pub fn move_command(
        &mut self,
        source: CommandLocation,
        destination: CommandDestination,
    ) -> Result<(), Error> {
        if self.command_at(source).is_none() {
            return Err(command_missing());
        }
        self.validate_destination(destination)?;

        let adjusted = match (source, destination) {
            (CommandLocation::Bar(source), CommandDestination::Bar(destination)) => {
                CommandDestination::Bar(if source < destination {
                    destination - 1
                } else {
                    destination
                })
            }
            (CommandLocation::Bar(source), CommandDestination::Group { group, command }) => {
                CommandDestination::Group {
                    group: if source < group { group - 1 } else { group },
                    command,
                }
            }
            (
                CommandLocation::Group {
                    group: source_group,
                    command: source_command,
                },
                CommandDestination::Group { group, command },
            ) => CommandDestination::Group {
                group,
                command: if source_group == group && source_command < command {
                    command - 1
                } else {
                    command
                },
            },
            (_, destination) => destination,
        };

        let command = self.take_command(source)?;
        self.insert_command_unchecked(adjusted, command);
        Ok(())
    }

    /// Moves a top-level item to an insertion position, both measured before removal.
    pub fn move_top_level_item(&mut self, source: usize, destination: usize) -> Result<(), Error> {
        if source >= self.items.len() || destination > self.items.len() {
            return Err(Error::Invalid(
                "the quick-command bar changed; the item can no longer be moved".into(),
            ));
        }
        let destination = if source < destination {
            destination - 1
        } else {
            destination
        };
        let item = self.items.remove(source);
        self.items.insert(destination, item);
        Ok(())
    }

    pub fn insert_command(
        &mut self,
        destination: CommandDestination,
        command: Command,
    ) -> Result<(), Error> {
        self.validate_destination(destination)?;
        self.insert_command_unchecked(destination, command);
        Ok(())
    }

    pub fn replace_command(
        &mut self,
        location: CommandLocation,
        command: Command,
    ) -> Result<(), Error> {
        *self.command_at_mut(location)? = command;
        Ok(())
    }

    /// Inserts a copy immediately after the source command in the same container.
    pub fn duplicate_command(&mut self, location: CommandLocation) -> Result<(), Error> {
        let copy = self
            .command_at(location)
            .cloned()
            .ok_or_else(command_missing)?;
        let destination = match location {
            CommandLocation::Bar(index) => CommandDestination::Bar(index + 1),
            CommandLocation::Group { group, command } => CommandDestination::Group {
                group,
                command: command + 1,
            },
        };
        self.insert_command(destination, copy)
    }

    pub fn set_hidden_from_bar(
        &mut self,
        location: CommandLocation,
        hidden: bool,
    ) -> Result<(), Error> {
        self.command_at_mut(location)?.hidden_from_bar = hidden;
        Ok(())
    }

    pub fn remove_command(&mut self, location: CommandLocation) -> Result<(), Error> {
        self.take_command(location).map(drop)
    }

    /// Resolves a drag anchor only against the exact model shown when it was captured.
    /// This allows intentional duplicates without treating equality as persistent identity.
    pub fn locate_in_snapshot(
        &self,
        snapshot: &Self,
        location: CommandLocation,
        command: &Command,
    ) -> Result<CommandLocation, Error> {
        self.require_snapshot(snapshot)?;
        if self.command_at(location) != Some(command) {
            return Err(command_missing());
        }
        Ok(location)
    }

    /// DnD is deliberately conservative until commands have persistent IDs.
    pub fn require_snapshot(&self, snapshot: &Self) -> Result<(), Error> {
        if self != snapshot {
            return Err(Error::Invalid(
                "Quick commands changed during the drag; retry using the updated list.".into(),
            ));
        }
        Ok(())
    }

    /// Finds a command after an external update. An equal command still at `location` is the
    /// one meant: equal commands cannot be told apart, so changing that one is the same as
    /// changing any other. Elsewhere, equal duplicates cannot establish identity.
    pub fn locate(
        &self,
        location: CommandLocation,
        command: &Command,
    ) -> Result<CommandLocation, Error> {
        if self.command_at(location) == Some(command) {
            return Ok(location);
        }
        let mut matches = self
            .iter_commands()
            .filter_map(|(location, candidate)| (candidate == command).then_some(location));
        let found = matches.next().ok_or_else(command_missing)?;
        if matches.next().is_some() {
            return Err(Error::Invalid(
                "the quick command is ambiguous after an update; retry using the current list"
                    .into(),
            ));
        }
        Ok(found)
    }

    pub fn set_icon(&mut self, location: CommandLocation, icon: Option<&str>) -> Result<(), Error> {
        self.command_at_mut(location)?.icon = icon.map(str::to_string);
        Ok(())
    }

    pub fn set_group_icon(&mut self, position: usize, icon: Option<&str>) -> Result<(), Error> {
        match self.items.get_mut(position) {
            Some(Item::Group(group)) => group.icon = icon.map(str::to_string),
            _ => return Err(group_missing()),
        }
        Ok(())
    }

    /// The group named `name`, or `None`.
    pub fn group(&self, name: &str) -> Option<&Group> {
        self.items.iter().find_map(|item| match item {
            Item::Group(group) if group.name == name => Some(group),
            _ => None,
        })
    }

    /// Inserts an empty group at a top-level position. Returns false if the name is taken or
    /// the position is no longer valid.
    pub fn add_group(&mut self, position: usize, name: &str) -> bool {
        if position > self.items.len() || self.group(name).is_some() {
            return false;
        }
        self.items.insert(
            position,
            Item::Group(Group {
                name: name.to_string(),
                icon: None,
                commands: Vec::new(),
            }),
        );
        true
    }

    pub fn rename_group(&mut self, index: usize, new: &str) -> Result<(), Error> {
        check_name("group", new)?;
        let old = match self.items.get(index) {
            Some(Item::Group(group)) => group.name.as_str(),
            _ => return Err(group_missing()),
        };
        if old == new {
            return Ok(());
        }
        if self.group(new).is_some() {
            return Err(Error::Invalid(format!("the group “{new}” already exists")));
        }
        match &mut self.items[index] {
            Item::Group(group) => group.name = new.to_string(),
            Item::Command(_) => unreachable!(),
        }
        Ok(())
    }

    /// Removes a group and keeps its commands as hidden, ungrouped library entries.
    pub fn remove_group(&mut self, index: usize) -> Result<(), Error> {
        let group = match self.items.get(index) {
            Some(Item::Group(_)) => match self.items.remove(index) {
                Item::Group(group) => group,
                Item::Command(_) => unreachable!(),
            },
            _ => return Err(group_missing()),
        };
        self.items.splice(
            index..index,
            group.commands.into_iter().map(|mut command| {
                command.hidden_from_bar = true;
                Item::Command(command)
            }),
        );
        Ok(())
    }
}

fn command_missing() -> Error {
    Error::Invalid(
        "the quick command is no longer in the list; it may have been changed elsewhere".into(),
    )
}

fn command_destination_missing() -> Error {
    Error::Invalid(
        "the quick-command destination no longer exists; the list may have changed elsewhere"
            .into(),
    )
}

fn group_missing() -> Error {
    Error::Invalid("the quick-command group is no longer in the list".into())
}

fn parse_document(text: &str) -> Result<(Commands, bool), Error> {
    // An empty file (or one with only comments) is an empty legacy list, not an error.
    if text.trim().is_empty()
        || text.lines().all(|line| {
            let line = line.trim();
            line.is_empty() || line.starts_with('#')
        })
    {
        return Ok((Commands::default(), true));
    }

    let value: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(text).map_err(|e| Error::Parse(e.to_string()))?;
    let is_v2 = value.as_mapping().is_some_and(|mapping| {
        mapping.contains_key(serde_yaml_ng::Value::String("version".into()))
    });

    let commands = if is_v2 {
        let document: V2 =
            serde_yaml_ng::from_value(value).map_err(|e| Error::Parse(e.to_string()))?;
        if document.version != 2 {
            return Err(Error::Parse(format!(
                "unsupported quick-command format version {}",
                document.version
            )));
        }
        Commands {
            items: document.items,
        }
    } else {
        let legacy: LegacyCommands =
            serde_yaml_ng::from_value(value).map_err(|e| Error::Parse(e.to_string()))?;
        migrate_legacy(legacy)?
    };
    commands.validate()?;
    Ok((commands, !is_v2))
}

fn migrate_legacy(legacy: LegacyCommands) -> Result<Commands, Error> {
    let mut seen = std::collections::HashSet::new();
    for group in &legacy.groups {
        check_name("group", &group.name)?;
        if !seen.insert(group.name.as_str()) {
            return Err(Error::Invalid(format!(
                "the group “{}” is listed twice",
                group.name
            )));
        }
    }
    for command in &legacy.commands {
        Command {
            name: command.name.clone(),
            text: command.text.clone(),
            icon: command.icon.clone(),
            confirm: command.confirm,
            hidden_from_bar: false,
        }
        .validate()?;
    }

    let mut commands: Vec<Option<LegacyCommand>> = legacy.commands.into_iter().map(Some).collect();
    let mut items = Vec::new();
    for legacy_group in legacy.groups {
        let mut grouped = Vec::new();
        for command in &mut commands {
            if command
                .as_ref()
                .is_some_and(|command| command.group.as_deref() == Some(&legacy_group.name))
            {
                grouped.push(Command::from(command.take().unwrap()));
            }
        }
        items.push(Item::Group(Group {
            name: legacy_group.name,
            icon: legacy_group.icon,
            commands: grouped,
        }));
    }
    items.extend(
        commands
            .into_iter()
            .flatten()
            .map(Command::from)
            .map(Item::Command),
    );
    Ok(Commands { items })
}

pub fn default_path(config_dir: &Path) -> PathBuf {
    config_dir.join(FILE_NAME)
}

/// Writes [`Commands::defaults`] to `path` if the file does not exist yet. Existing files
/// (including an empty `items: []` user file or symlinks) are never overwritten.
pub fn seed_defaults(path: &Path, russian: bool) -> Result<bool, Error> {
    let defaults = Commands::defaults(russian);
    defaults.validate()?;
    let text = serde_yaml_ng::to_string(&defaults).map_err(|e| Error::Parse(e.to_string()))?;
    Ok(korterm_core::files::write_private_if_missing(path, &text)?)
}

/// Changes the file: reads it again, applies `change` and writes the result. A change that leaves
/// the list as it is writes nothing. Before the first changed write of a legacy file, its exact
/// contents are preserved next to it as `quick-commands.yaml.v1.bak`.
pub fn update(
    path: &Path,
    change: impl FnOnce(&mut Commands) -> Result<(), Error>,
) -> Result<(), Error> {
    let (before, legacy, existed) = match fs::read_to_string(path) {
        Ok(text) => {
            let (commands, legacy) = parse_document(&text)?;
            (commands, legacy, true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Commands::default(), false, false),
        Err(e) => return Err(e.into()),
    };
    let mut list = before.clone();
    change(&mut list)?;
    if list == before {
        return Ok(());
    }

    // Validate and serialize before making a backup, so a rejected edit has no side effects.
    list.validate()?;
    let text = serde_yaml_ng::to_string(&list).map_err(|e| Error::Parse(e.to_string()))?;
    if legacy && existed {
        let backup = legacy_backup_path(path);
        if !backup.exists() {
            fs::copy(path, backup)?;
        }
    }
    Ok(korterm_core::files::write_private(path, &text)?)
}

fn legacy_backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".v1.bak");
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str, text: &str) -> Command {
        Command {
            name: name.into(),
            text: text.into(),
            icon: None,
            confirm: false,
            hidden_from_bar: false,
        }
    }

    fn group(name: &str, commands: Vec<Command>) -> Item {
        Item::Group(Group {
            name: name.into(),
            icon: None,
            commands,
        })
    }

    fn command_names(list: &Commands) -> Vec<&str> {
        list.iter_commands()
            .map(|(_, command)| command.name.as_str())
            .collect()
    }

    fn top_names(list: &Commands) -> Vec<&str> {
        list.items
            .iter()
            .map(|item| match item {
                Item::Command(command) => command.name.as_str(),
                Item::Group(group) => group.name.as_str(),
            })
            .collect()
    }

    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("korterm-quick-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Sandbox(dir)
        }

        fn path(&self) -> PathBuf {
            default_path(&self.0)
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn split_run_removes_one_final_line_break() {
        assert_eq!(split_run("ls\n"), ("ls", true));
        assert_eq!(split_run("ls\r\n"), ("ls", true));
        assert_eq!(split_run("ls\r"), ("ls", true));
        assert_eq!(split_run("cd /tmp"), ("cd /tmp", false));
        assert_eq!(split_run("a\nb"), ("a\nb", false));
        assert_eq!(split_run("a\nb\n\n"), ("a\nb\n", true));
        assert_eq!(split_run("\n"), ("", true));
        assert_eq!(split_run(""), ("", false));
    }

    #[test]
    fn group_icons_default_to_none_in_old_documents() {
        for yaml in [
            "version: 2\nitems:\n  - type: group\n    name: tools\n",
            "groups:\n  - name: tools\ncommands: []\n",
        ] {
            let list = Commands::parse(yaml).unwrap();
            assert_eq!(list.group("tools").unwrap().icon, None);
            assert!(!serde_yaml_ng::to_string(&list).unwrap().contains("icon:"));
        }
    }

    #[test]
    fn group_icon_round_trip_reset_and_rename_preserve_commands() {
        let mut payload = command("same", "echo test\n");
        payload.icon = Some("command-icon".into());
        payload.confirm = true;
        let mut list = Commands {
            items: vec![
                Item::Command(command("outside", "pwd")),
                group("tools", vec![payload.clone(), payload.clone()]),
            ],
        };
        list.set_group_icon(1, Some("group-icon")).unwrap();
        list.rename_group(1, "renamed").unwrap();
        let renamed = list.group("renamed").unwrap();
        assert_eq!(renamed.icon.as_deref(), Some("group-icon"));
        assert_eq!(renamed.commands, vec![payload.clone(), payload]);
        let text = serde_yaml_ng::to_string(&list).unwrap();
        assert_eq!(Commands::parse(&text).unwrap(), list);
        list.set_group_icon(1, None).unwrap();
        assert_eq!(list.group("renamed").unwrap().icon, None);
        let text = serde_yaml_ng::to_string(&list).unwrap();
        assert!(!text.contains("group-icon"));
        assert_eq!(Commands::parse(&text).unwrap(), list);
        let before = list.clone();
        assert!(list.set_group_icon(0, Some("wrong")).is_err());
        assert!(list.set_group_icon(99, None).is_err());
        assert_eq!(list, before);
    }

    #[test]
    fn legacy_group_icon_migrates_without_changing_command_payload_or_duplicates() {
        let list = Commands::parse(
            "groups:\n  - name: tools\n    icon: group-icon\ncommands:\n\
             \x20 - name: same\n    text: \"echo test\\n\"\n    icon: command-icon\n    confirm: true\n    group: tools\n\
             \x20 - name: same\n    text: \"echo test\\n\"\n    icon: command-icon\n    confirm: true\n    group: tools\n",
        ).unwrap();
        let group = list.group("tools").unwrap();
        assert_eq!(group.icon.as_deref(), Some("group-icon"));
        let mut payload = command("same", "echo test\n");
        payload.icon = Some("command-icon".into());
        payload.confirm = true;
        assert_eq!(group.commands, vec![payload.clone(), payload]);
        let text = serde_yaml_ng::to_string(&list).unwrap();
        assert_eq!(Commands::parse(&text).unwrap(), list);
    }

    #[test]
    fn parses_v2_and_serializes_versioned_tagged_items() {
        let yaml = "version: 2\n\
                    items:\n\
                    \x20 - type: command\n\
                    \x20   name: before\n\
                    \x20   text: 'one'\n\
                    \x20 - type: group\n\
                    \x20   name: tools\n\
                    \x20   commands:\n\
                    \x20     - name: inside\n\
                    \x20       text: \"two\\n\"\n\
                    \x20 - type: command\n\
                    \x20   name: after\n\
                    \x20   text: 'three'\n";
        let list = Commands::parse(yaml).unwrap();
        assert_eq!(top_names(&list), ["before", "tools", "after"]);
        assert_eq!(command_names(&list), ["before", "inside", "after"]);
        assert!(list
            .command_at(CommandLocation::Group {
                group: 1,
                command: 0
            })
            .unwrap()
            .runs());

        let serialized = serde_yaml_ng::to_string(&list).unwrap();
        assert!(serialized.starts_with("version: 2\nitems:"));
        assert!(serialized.contains("type: command"));
        assert!(serialized.contains("type: group"));
        assert_eq!(Commands::parse(&serialized).unwrap(), list);
    }

    #[test]
    fn v2_rejects_wrong_versions_unknown_fields_and_legacy_group_links() {
        assert!(Commands::parse("version: 1\nitems: []\n").is_err());
        assert!(Commands::parse("version: 2\nitems: []\nextra: true\n").is_err());
        assert!(Commands::parse(
            "version: 2\nitems:\n  - type: command\n    name: x\n    text: x\n    group: old\n"
        )
        .is_err());
    }

    #[test]
    fn legacy_migration_preserves_visual_and_command_order_and_empty_groups() {
        let list = Commands::parse(
            "commands:\n\
             \x20 - name: ungrouped first\n\
             \x20   text: u1\n\
             \x20 - name: beta first\n\
             \x20   text: b1\n\
             \x20   group: beta\n\
             \x20 - name: alpha first\n\
             \x20   text: a1\n\
             \x20   group: alpha\n\
             \x20 - name: stale\n\
             \x20   text: s\n\
             \x20   group: missing\n\
             \x20 - name: beta second\n\
             \x20   text: b2\n\
             \x20   group: beta\n\
             \x20 - name: ungrouped second\n\
             \x20   text: u2\n\
             groups:\n\
             \x20 - name: beta\n\
             \x20 - name: empty\n\
             \x20 - name: alpha\n",
        )
        .unwrap();

        assert_eq!(
            top_names(&list),
            [
                "beta",
                "empty",
                "alpha",
                "ungrouped first",
                "stale",
                "ungrouped second"
            ]
        );
        assert_eq!(
            command_names(&list),
            [
                "beta first",
                "beta second",
                "alpha first",
                "ungrouped first",
                "stale",
                "ungrouped second"
            ]
        );
        match &list.items[1] {
            Item::Group(group) => assert!(group.commands.is_empty()),
            _ => panic!("empty legacy group was not preserved"),
        }
    }

    #[test]
    fn empty_and_pre_group_legacy_documents_still_load() {
        assert_eq!(Commands::parse("").unwrap(), Commands::default());
        assert_eq!(Commands::parse("# nothing\n").unwrap(), Commands::default());
        assert_eq!(
            Commands::parse("commands: []\n").unwrap(),
            Commands::default()
        );
        let list = Commands::parse("commands:\n  - name: up\n    text: \"uptime\\n\"\n").unwrap();
        assert_eq!(command_names(&list), ["up"]);
    }

    #[test]
    fn text_icons_confirmation_and_line_breaks_round_trip() {
        let mut icon = command("run", "uptime\n");
        icon.icon = Some("utilities-terminal".into());
        icon.confirm = true;
        let list = Commands {
            items: vec![
                Item::Command(icon),
                Item::Command(command("type", "cd /tmp")),
                group("scripts", vec![command("script", "a\n  b\n\tc\n")]),
                Item::Command(command("trailing blank", "a\n\n")),
            ],
        };
        let text = serde_yaml_ng::to_string(&list).unwrap();
        assert_eq!(Commands::parse(&text).unwrap(), list);
        assert!(text.contains("icon: utilities-terminal"));
        assert!(text.contains("confirm: true"));
    }

    #[test]
    fn validation_checks_nested_commands_and_unique_valid_group_names() {
        let refused = |yaml: &str| Commands::parse(yaml).is_err();
        assert!(refused(
            "version: 2\nitems:\n  - type: command\n    name: ''\n    text: ls\n"
        ));
        assert!(refused("version: 2\nitems:\n  - type: group\n    name: g\n    commands:\n      - name: x\n        text: ''\n"));
        assert!(refused(
            "version: 2\nitems:\n  - type: group\n    name: g\n  - type: group\n    name: g\n"
        ));
        assert!(refused("commands: []\ngroups:\n  - name: g\n  - name: g\n"));
        assert!(refused("other: 1\n"));

        let mut list = Commands::default();
        list.items
            .push(Item::Command(command("big", &"x".repeat(TEXT_MAX + 1))));
        assert!(list.validate().is_err());
    }

    #[test]
    fn library_only_commands_keep_their_payload_group_and_position_after_reload() {
        let yaml = "version: 2\nitems:\n  - type: command\n    name: one\n    text: one\n  - type: group\n    name: tools\n    commands:\n      - name: two\n        text: two\n        confirm: true\n        icon: terminal-2\n";
        let original = Commands::parse(yaml).unwrap();
        let mut list = original.clone();
        let positions = [
            CommandLocation::Bar(0),
            CommandLocation::Group {
                group: 1,
                command: 0,
            },
        ];
        for at in positions {
            assert!(!list.command_at(at).unwrap().hidden_from_bar);
            list.set_hidden_from_bar(at, true).unwrap();
        }
        let mut loaded = Commands::parse(&serde_yaml_ng::to_string(&list).unwrap()).unwrap();
        assert_eq!(loaded, list);
        assert_eq!(loaded.iter_commands().count(), 2);
        for at in positions {
            loaded.set_hidden_from_bar(at, false).unwrap();
        }
        assert_eq!(loaded, original);
        list.remove_command(positions[1]).unwrap();
        assert_eq!(list.iter_commands().count(), 1);
        assert!(list.command_at(positions[0]).unwrap().hidden_from_bar);
    }

    #[test]
    fn iter_commands_and_command_at_report_visual_locations() {
        let list = Commands {
            items: vec![
                Item::Command(command("a", "1")),
                group("g", vec![command("b", "2"), command("c", "3")]),
                Item::Command(command("d", "4")),
            ],
        };
        let locations: Vec<_> = list.iter_commands().map(|(location, _)| location).collect();
        assert_eq!(
            locations,
            [
                CommandLocation::Bar(0),
                CommandLocation::Group {
                    group: 1,
                    command: 0
                },
                CommandLocation::Group {
                    group: 1,
                    command: 1
                },
                CommandLocation::Bar(2),
            ]
        );
        assert_eq!(list.command_at(locations[2]).unwrap().name, "c");
        assert!(list.command_at(CommandLocation::Bar(1)).is_none());
        assert!(list
            .command_at(CommandLocation::Group {
                group: 0,
                command: 0
            })
            .is_none());
    }

    #[test]
    fn move_command_adjusts_indices_within_bar_and_group() {
        let mut list = Commands {
            items: vec![
                Item::Command(command("a", "1")),
                Item::Command(command("b", "2")),
                Item::Command(command("c", "3")),
                group(
                    "g",
                    vec![command("d", "4"), command("e", "5"), command("f", "6")],
                ),
            ],
        };
        list.move_command(CommandLocation::Bar(0), CommandDestination::Bar(3))
            .unwrap();
        assert_eq!(top_names(&list), ["b", "c", "a", "g"]);
        list.move_command(CommandLocation::Bar(2), CommandDestination::Bar(0))
            .unwrap();
        assert_eq!(top_names(&list), ["a", "b", "c", "g"]);

        list.move_command(
            CommandLocation::Group {
                group: 3,
                command: 0,
            },
            CommandDestination::Group {
                group: 3,
                command: 3,
            },
        )
        .unwrap();
        assert_eq!(command_names(&list), ["a", "b", "c", "e", "f", "d"]);
        list.move_command(
            CommandLocation::Group {
                group: 3,
                command: 2,
            },
            CommandDestination::Group {
                group: 3,
                command: 0,
            },
        )
        .unwrap();
        assert_eq!(command_names(&list), ["a", "b", "c", "d", "e", "f"]);
    }

    #[test]
    fn move_command_adjusts_destination_group_after_removing_a_bar_command() {
        let mut list = Commands {
            items: vec![
                Item::Command(command("a", "1")),
                Item::Command(command("b", "2")),
                group("g", vec![command("c", "3")]),
                Item::Command(command("d", "4")),
            ],
        };
        list.move_command(
            CommandLocation::Bar(0),
            CommandDestination::Group {
                group: 2,
                command: 1,
            },
        )
        .unwrap();
        assert_eq!(top_names(&list), ["b", "g", "d"]);
        assert_eq!(command_names(&list), ["b", "c", "a", "d"]);

        list.move_command(
            CommandLocation::Group {
                group: 1,
                command: 0,
            },
            CommandDestination::Bar(3),
        )
        .unwrap();
        assert_eq!(top_names(&list), ["b", "g", "d", "c"]);
    }

    #[test]
    fn move_command_rejects_stale_locations_without_mutating() {
        let list = Commands {
            items: vec![Item::Command(command("a", "1")), group("g", vec![])],
        };
        for (source, destination) in [
            (CommandLocation::Bar(1), CommandDestination::Bar(0)),
            (CommandLocation::Bar(0), CommandDestination::Bar(3)),
            (
                CommandLocation::Bar(0),
                CommandDestination::Group {
                    group: 0,
                    command: 0,
                },
            ),
            (
                CommandLocation::Bar(0),
                CommandDestination::Group {
                    group: 1,
                    command: 1,
                },
            ),
        ] {
            let mut changed = list.clone();
            assert!(changed.move_command(source, destination).is_err());
            assert_eq!(changed, list);
        }
    }

    #[test]
    fn top_level_items_move_with_pre_removal_insertion_indices() {
        let mut list = Commands {
            items: vec![
                Item::Command(command("a", "1")),
                group("g", vec![]),
                Item::Command(command("b", "2")),
                Item::Command(command("c", "3")),
            ],
        };
        list.move_top_level_item(0, 4).unwrap();
        assert_eq!(top_names(&list), ["g", "b", "c", "a"]);
        list.move_top_level_item(3, 1).unwrap();
        assert_eq!(top_names(&list), ["g", "a", "b", "c"]);
        let before = list.clone();
        assert!(list.move_top_level_item(4, 0).is_err());
        assert!(list.move_top_level_item(0, 5).is_err());
        assert_eq!(list, before);
    }

    #[test]
    fn insert_replace_duplicate_remove_set_icon_and_locate_use_locations() {
        let mut list = Commands {
            items: vec![group("g", vec![command("a", "1")])],
        };
        list.insert_command(CommandDestination::Bar(0), command("b", "2"))
            .unwrap();
        list.insert_command(
            CommandDestination::Group {
                group: 1,
                command: 1,
            },
            command("c", "3"),
        )
        .unwrap();
        list.replace_command(
            CommandLocation::Group {
                group: 1,
                command: 0,
            },
            command("x", "9"),
        )
        .unwrap();
        list.duplicate_command(CommandLocation::Group {
            group: 1,
            command: 1,
        })
        .unwrap();
        list.set_icon(CommandLocation::Bar(0), Some("terminal"))
            .unwrap();
        assert_eq!(
            list.command_at(CommandLocation::Bar(0))
                .unwrap()
                .icon
                .as_deref(),
            Some("terminal")
        );
        list.set_icon(CommandLocation::Bar(0), None).unwrap();
        assert_eq!(command_names(&list), ["b", "x", "c", "c"]);

        let remembered = command("c", "3");
        assert!(list.locate(CommandLocation::Bar(99), &remembered).is_err());
        // An equal value still at the old position is the command meant, even with a duplicate.
        let at = CommandLocation::Group {
            group: 1,
            command: 1,
        };
        assert_eq!(list.locate(at, &remembered).unwrap(), at);
        // From another position, the duplicate makes the answer ambiguous.
        assert!(list.locate(CommandLocation::Bar(1), &remembered).is_err());
        list.remove_command(CommandLocation::Group {
            group: 1,
            command: 1,
        })
        .unwrap();
        assert_eq!(command_names(&list), ["b", "x", "c"]);
        assert!(list
            .replace_command(CommandLocation::Bar(1), command("no", "no"))
            .is_err());
    }

    #[test]
    fn snapshot_resolution_allows_duplicates_only_in_unchanged_model() {
        let duplicate = command("same", "echo test");
        let snapshot = Commands {
            items: vec![
                Item::Command(duplicate.clone()),
                Item::Command(duplicate.clone()),
            ],
        };
        assert_eq!(
            snapshot
                .locate_in_snapshot(&snapshot, CommandLocation::Bar(1), &duplicate)
                .unwrap(),
            CommandLocation::Bar(1)
        );
        let mut changed = snapshot.clone();
        changed.remove_command(CommandLocation::Bar(0)).unwrap();
        // An equal duplicate now occupies the original index: value equality is not identity.
        assert_eq!(
            changed.command_at(CommandLocation::Bar(0)),
            Some(&duplicate)
        );
        assert!(changed
            .locate_in_snapshot(&snapshot, CommandLocation::Bar(0), &duplicate)
            .is_err());
        assert!(changed.require_snapshot(&snapshot).is_err());
    }

    #[test]
    fn locate_refuses_cross_container_ambiguity_and_handles_unique_shift() {
        let remembered = command("same", "echo test");
        let mut list = Commands {
            items: vec![
                Item::Command(remembered.clone()),
                group("g", vec![remembered.clone()]),
            ],
        };
        assert_eq!(
            list.locate(CommandLocation::Bar(0), &remembered).unwrap(),
            CommandLocation::Bar(0)
        );
        assert!(list.locate(CommandLocation::Bar(99), &remembered).is_err());
        list.remove_command(CommandLocation::Bar(0)).unwrap();
        assert_eq!(
            list.locate(CommandLocation::Bar(99), &remembered).unwrap(),
            CommandLocation::Group {
                group: 0,
                command: 0
            }
        );
        assert!(list
            .locate(CommandLocation::Bar(0), &command("missing", "false"))
            .is_err());
    }

    #[test]
    fn rejected_stale_drag_preserves_external_file_bytes() {
        let sandbox = Sandbox::new("stale-drag");
        let path = sandbox.path();
        let duplicate = command("same", "echo test");
        let snapshot = Commands {
            items: vec![
                Item::Command(duplicate.clone()),
                Item::Command(duplicate.clone()),
            ],
        };
        let external = Commands {
            items: vec![Item::Command(duplicate.clone())],
        };
        external.save(&path).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(update(&path, |list| {
            let source = list.locate_in_snapshot(&snapshot, CommandLocation::Bar(0), &duplicate)?;
            list.move_command(source, CommandDestination::Bar(list.items.len()))
        })
        .is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(Commands::load(&path).unwrap(), external);
    }

    #[test]
    fn group_operations_use_top_level_positions_and_removal_flattens_in_place() {
        let mut list = Commands {
            items: vec![
                Item::Command(command("a", "1")),
                Item::Command(command("d", "4")),
            ],
        };
        assert!(list.add_group(1, "tools"));
        assert!(!list.add_group(0, "tools"));
        assert!(!list.add_group(4, "far"));
        list.insert_command(
            CommandDestination::Group {
                group: 1,
                command: 0,
            },
            command("b", "2"),
        )
        .unwrap();
        list.insert_command(
            CommandDestination::Group {
                group: 1,
                command: 1,
            },
            command("c", "3"),
        )
        .unwrap();
        list.rename_group(1, "renamed").unwrap();
        assert_eq!(list.group("renamed").unwrap().commands.len(), 2);
        assert!(list.add_group(3, "other"));
        assert!(list.rename_group(1, "other").is_err());
        list.remove_group(1).unwrap();
        assert_eq!(top_names(&list), ["a", "b", "c", "d", "other"]);
        assert_eq!(
            list.iter_commands()
                .map(|(_, c)| c.hidden_from_bar)
                .collect::<Vec<_>>(),
            [false, true, true, false]
        );
        assert!(list.remove_group(0).is_err());
    }

    #[test]
    fn removing_an_empty_group_removes_only_that_item() {
        let mut list = Commands {
            items: vec![
                Item::Command(command("a", "1")),
                group("empty", vec![]),
                Item::Command(command("b", "2")),
            ],
        };
        list.remove_group(1).unwrap();
        assert_eq!(top_names(&list), ["a", "b"]);
    }

    #[test]
    fn missing_file_is_empty_and_changed_update_creates_v2() {
        let sandbox = Sandbox::new("create-v2");
        let path = sandbox.path();
        assert_eq!(Commands::load(&path).unwrap(), Commands::default());
        update(&path, |list| {
            list.insert_command(CommandDestination::Bar(0), command("up", "uptime\n"))
        })
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("version: 2\nitems:"));
        assert_eq!(command_names(&Commands::load(&path).unwrap()), ["up"]);
        assert!(!legacy_backup_path(&path).exists());
    }

    #[test]
    fn unchanged_legacy_update_does_not_rewrite_or_create_backup() {
        let sandbox = Sandbox::new("unchanged-legacy");
        let path = sandbox.path();
        fs::create_dir_all(&sandbox.0).unwrap();
        let text = "# mine\ncommands:\n  - name: up\n    text: \"uptime\\n\"\n";
        fs::write(&path, text).unwrap();
        update(&path, |_| Ok(())).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert!(!legacy_backup_path(&path).exists());
    }

    #[test]
    fn changed_legacy_update_backs_up_exact_v1_and_writes_v2_once() {
        let sandbox = Sandbox::new("migrate-backup");
        let path = sandbox.path();
        fs::create_dir_all(&sandbox.0).unwrap();
        let legacy = "# hand written\ncommands:\n  - name: up\n    text: \"uptime\\n\"\n";
        fs::write(&path, legacy).unwrap();
        update(&path, |list| {
            list.insert_command(CommandDestination::Bar(1), command("disk", "df -h\n"))
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(legacy_backup_path(&path)).unwrap(),
            legacy
        );
        let v2 = fs::read_to_string(&path).unwrap();
        assert!(v2.starts_with("version: 2\nitems:"));

        update(&path, |list| list.remove_command(CommandLocation::Bar(1))).unwrap();
        assert_eq!(
            fs::read_to_string(legacy_backup_path(&path)).unwrap(),
            legacy
        );
    }

    #[test]
    fn invalid_update_keeps_legacy_file_and_creates_no_backup() {
        let sandbox = Sandbox::new("invalid");
        let path = sandbox.path();
        fs::create_dir_all(&sandbox.0).unwrap();
        let legacy = "commands:\n  - name: up\n    text: \"uptime\\n\"\n";
        fs::write(&path, legacy).unwrap();
        assert!(update(&path, |list| {
            list.insert_command(CommandDestination::Bar(1), command("", "x"))
        })
        .is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), legacy);
        assert!(!legacy_backup_path(&path).exists());
    }

    #[test]
    fn unreadable_file_is_an_error_and_is_not_overwritten() {
        let sandbox = Sandbox::new("broken");
        let path = sandbox.path();
        fs::create_dir_all(&sandbox.0).unwrap();
        fs::write(&path, "commands: [oops\n").unwrap();
        assert!(Commands::load(&path).is_err());
        assert!(update(&path, |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "commands: [oops\n");
    }

    #[test]
    fn the_way_of_sending_decides_enter() {
        let typed = command("t", "cd /tmp");
        let run = command("r", "ls\n");
        assert!(!typed.runs_as(Send::AsWritten) && run.runs_as(Send::AsWritten));
        assert!(typed.runs_as(Send::Run) && run.runs_as(Send::Run));
        assert!(!typed.runs_as(Send::Type) && !run.runs_as(Send::Type));
    }

    #[test]
    fn default_examples_have_three_groups_three_commands_and_seed_once() {
        let en = Commands::defaults(false);
        let ru = Commands::defaults(true);
        for defaults in [&en, &ru] {
            defaults.validate().unwrap();
            let groups: Vec<_> = defaults
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Group(group) => Some(group),
                    Item::Command(_) => None,
                })
                .collect();
            let commands = defaults
                .items
                .iter()
                .filter(|item| matches!(item, Item::Command(_)))
                .count();
            assert_eq!(groups.len(), 3);
            assert_eq!(commands, 3);
            for group in groups {
                assert_eq!(group.commands.len(), 3);
            }
        }
        assert_eq!(en.items.len(), ru.items.len());
        for (en_item, ru_item) in en.items.iter().zip(&ru.items) {
            match (en_item, ru_item) {
                (Item::Group(eg), Item::Group(rg)) => {
                    assert_ne!(eg.name, rg.name);
                    assert_eq!(eg.icon, rg.icon);
                    for (ec, rc) in eg.commands.iter().zip(&rg.commands) {
                        assert_ne!(ec.name, rc.name);
                        assert_eq!(ec.text, rc.text);
                        assert_eq!(ec.icon, rc.icon);
                    }
                }
                (Item::Command(ec), Item::Command(rc)) => {
                    assert_ne!(ec.name, rc.name);
                    assert_eq!(ec.text, rc.text);
                    assert_eq!(ec.icon, rc.icon);
                }
                _ => panic!("en/ru item order mismatch"),
            }
        }

        let sandbox = Sandbox::new("seed-defaults");
        let path = sandbox.path();
        assert!(seed_defaults(&path, false).unwrap());
        let loaded = Commands::load(&path).unwrap();
        assert_eq!(loaded, Commands::defaults(false));

        // Second call never overwrites, even after the user clears every command, leaves an empty
        // file, or leaves a comment-only file.
        assert!(!seed_defaults(&path, true).unwrap());
        Commands::default().save(&path).unwrap();
        assert!(!seed_defaults(&path, false).unwrap());
        assert_eq!(Commands::load(&path).unwrap(), Commands::default());

        for kept in ["", "# custom comment\n"] {
            let empty_sandbox = Sandbox::new("seed-empty");
            fs::create_dir_all(&empty_sandbox.0).unwrap();
            let empty_path = empty_sandbox.path();
            fs::write(&empty_path, kept).unwrap();
            assert!(!seed_defaults(&empty_path, false).unwrap());
            assert_eq!(fs::read_to_string(&empty_path).unwrap(), kept);
        }

        // Broken symlinks are also left untouched rather than written through.
        let link_sandbox = Sandbox::new("seed-symlink");
        fs::create_dir_all(&link_sandbox.0).unwrap();
        let link_path = link_sandbox.path();
        let missing_target = link_sandbox.0.join("missing-target.yaml");
        std::os::unix::fs::symlink(&missing_target, &link_path).unwrap();
        assert!(!seed_defaults(&link_path, false).unwrap());
        assert!(!missing_target.exists());
    }
}
