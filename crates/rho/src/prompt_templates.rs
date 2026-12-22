//! Prompt templates: the texts `/prompt:<name>` expands, from the user's
//! `~/.rho/prompts/`, the project's `.rho/prompts/` and `config.toml`.
//!
//! [`Definitions`] is the one account of which files count and which of two
//! templates of a name wins. A session takes the winners from it, and the
//! daemon's `rho/prompt_templates/list` shows all of it.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

pub type PromptTemplates = BTreeMap<String, String>;

/// Templates on disk under `home` and `cwd`'s project ancestors, then the
/// `configured` ones from config, which win on a name conflict.
pub(crate) fn load(
    cwd: &Path,
    home: Option<&Path>,
    configured: PromptTemplates,
) -> PromptTemplates {
    Definitions::find(Some(cwd), home, configured).into_templates()
}

/// Every prompt template a session finds, used or not.
pub(crate) struct Definitions {
    /// Lowest precedence first.
    all: Vec<Definition>,
    /// The index in `all` of the usable definition that wins each name, by
    /// the name in lower case.
    used: BTreeMap<String, usize>,
}

/// One prompt template, as its file or `config.toml` holds it.
pub(crate) struct Definition {
    /// What follows `/prompt:`, whether or not rho can use it.
    pub(crate) name: String,
    pub(crate) origin: Origin,
    pub(crate) contents: Contents,
    /// Why rho skips it, when it does.
    pub(crate) skipped: Option<String>,
}

/// Where a prompt template comes from.
pub(crate) enum Origin {
    /// A file of [`crate::paths::user_prompts_dir`].
    Global(PathBuf),
    /// A file of the project's.
    Project(PathBuf),
    /// `config.toml`'s `[prompt_templates]`.
    Config,
}

/// What a prompt template's file held.
pub(crate) enum Contents {
    Text(String),
    NotUtf8(Vec<u8>),
    Unreadable(io::Error),
}

impl Definitions {
    /// The templates a session in `cwd` finds, or without one those no
    /// project adds to.
    pub(crate) fn find(
        cwd: Option<&Path>,
        home: Option<&Path>,
        configured: PromptTemplates,
    ) -> Self {
        let global = home.map(crate::paths::user_prompts_dir);
        let is_global = |folder: &Path| {
            global
                .as_deref()
                .is_some_and(|global| crate::plugins::state::same_location(folder, global))
        };
        let mut folders: Vec<PathBuf> = cwd
            .map(crate::workspace::project_ancestor_dirs)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .map(|dir| dir.join(".rho").join("prompts"))
            .collect();
        // A session in the home, or below it in one repository, finds the
        // global folder again as a project's, at that precedence.
        if !folders.iter().any(|folder| is_global(folder)) {
            folders.splice(0..0, global.clone());
        }

        let mut found = Self {
            all: Vec::new(),
            used: BTreeMap::new(),
        };
        for folder in &folders {
            let origin = if is_global(folder) {
                Origin::Global
            } else {
                Origin::Project
            };
            for path in template_paths(folder) {
                if let Some(definition) = Definition::read(path, origin) {
                    found.add(definition);
                }
            }
        }
        for (name, text) in configured {
            // Checked as the config loaded.
            found.add(Definition {
                name,
                origin: Origin::Config,
                contents: Contents::Text(text),
                skipped: None,
            });
        }
        found
    }

    fn add(&mut self, definition: Definition) {
        if definition.skipped.is_none() {
            self.used
                .insert(definition.name.to_ascii_lowercase(), self.all.len());
        }
        self.all.push(definition);
    }

    /// Each definition, lowest precedence first, with the one that wins its
    /// name, which may be itself. A skipped one has none.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Definition, Option<&Definition>)> {
        self.all.iter().map(|definition| {
            let winner = definition
                .skipped
                .is_none()
                .then(|| &self.all[self.used[&definition.name.to_ascii_lowercase()]]);
            (definition, winner)
        })
    }

    /// The templates in use, as a session expands them: a file's without
    /// the whitespace around it.
    fn into_templates(self) -> PromptTemplates {
        let used: BTreeSet<usize> = self.used.into_values().collect();
        self.all
            .into_iter()
            .enumerate()
            .filter(|(index, _)| used.contains(index))
            .filter_map(
                |(_, definition)| match (definition.contents, definition.origin) {
                    (Contents::Text(text), Origin::Config) => Some((definition.name, text)),
                    (Contents::Text(text), Origin::Global(_) | Origin::Project(_)) => {
                        Some((definition.name, text.trim().to_owned()))
                    }
                    (Contents::NotUtf8(_) | Contents::Unreadable(_), _) => None,
                },
            )
            .collect()
    }
}

impl Definition {
    /// The template in the file at `path`; `None` when its name is not
    /// Unicode, so nothing could name it.
    fn read(path: PathBuf, origin: fn(PathBuf) -> Origin) -> Option<Self> {
        let name = file_template_name(&path)?.to_owned();
        let contents = match std::fs::read(&path).map(String::from_utf8) {
            Ok(Ok(text)) => Contents::Text(text),
            Ok(Err(error)) => Contents::NotUtf8(error.into_bytes()),
            Err(error) => Contents::Unreadable(error),
        };
        let skipped = match &contents {
            Contents::Text(text) => validate_entry(&name, text)
                .err()
                .map(|error| error.to_string()),
            Contents::NotUtf8(_) => Some("the file is not UTF-8 text".to_owned()),
            Contents::Unreadable(error) => Some(format!("could not read the file: {error}")),
        };
        Some(Self {
            name,
            origin: origin(path),
            contents,
            skipped,
        })
    }
}

/// The name of the template the file at `path` makes: its own without the
/// `.md` or `.txt` a template file ends in.
pub(crate) fn file_template_name(path: &Path) -> Option<&str> {
    matches!(path.extension()?.to_str()?, "md" | "txt")
        .then(|| path.file_stem()?.to_str())
        .flatten()
}

fn template_paths(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut paths = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| file_template_name(path).is_some() && path.is_file())
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

pub fn validate(templates: &PromptTemplates) -> anyhow::Result<()> {
    let mut names = BTreeSet::new();
    for (name, template) in templates {
        validate_entry(name, template)?;
        if !names.insert(name.to_ascii_lowercase()) {
            anyhow::bail!(
                "prompt template name '/{name}' conflicts with another template name (names are case-insensitive)"
            );
        }
    }
    Ok(())
}

/// Whether a template file or `config.toml` may define `name` as `template`.
pub(crate) fn validate_entry(name: &str, template: &str) -> anyhow::Result<()> {
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
    {
        anyhow::bail!(
            "invalid prompt template name '{name}': use only letters, numbers, '-' and '_'"
        );
    }
    if crate::commands::COMMANDS
        .iter()
        .any(|command| command.name.eq_ignore_ascii_case(name))
    {
        anyhow::bail!("prompt template '/{name}' conflicts with a built-in command");
    }
    if template.trim().is_empty() {
        anyhow::bail!("prompt template '/{name}' cannot be empty");
    }
    Ok(())
}

pub fn description(template: &str) -> String {
    template.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn find<'a>(templates: &'a PromptTemplates, name: &str) -> Option<&'a str> {
    templates
        .iter()
        .find(|(template_name, _)| template_name.eq_ignore_ascii_case(name))
        .map(|(_, template)| template.as_str())
}

/// The template name in a namespaced command, with a case-insensitive prefix.
pub(crate) fn command_template_name(command: &str) -> Option<&str> {
    const PREFIX: &str = "prompt:";
    command
        .get(..PREFIX.len())
        .filter(|prefix| prefix.eq_ignore_ascii_case(PREFIX))
        .map(|_| &command[PREFIX.len()..])
}

/// Expands a template with the text typed after its command.
///
/// `$ARGUMENTS` takes all of that text and `$1`..`$n` take its
/// whitespace-separated arguments; double quotes group words with spaces.
/// A missing positional argument expands to nothing. A template without
/// placeholders gets the text appended instead.
pub fn expand(template: &str, trailing_text: &str) -> String {
    let trailing_text = trailing_text.trim();
    let arguments = split_arguments(trailing_text);
    let mut expanded = String::with_capacity(template.len() + trailing_text.len());
    let mut rest = template;
    let mut substituted = false;
    while let Some(index) = rest.find('$') {
        expanded.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        match placeholder(after) {
            Some((Placeholder::All, len)) => {
                substituted = true;
                expanded.push_str(trailing_text);
                rest = &after[len..];
            }
            Some((Placeholder::Position(position), len)) => {
                substituted = true;
                if let Some(argument) = arguments.get(position - 1) {
                    expanded.push_str(argument);
                }
                rest = &after[len..];
            }
            None => {
                expanded.push('$');
                rest = after;
            }
        }
    }
    expanded.push_str(rest);
    if !substituted && !trailing_text.is_empty() {
        expanded.push(' ');
        expanded.push_str(trailing_text);
    }
    expanded
}

/// Palette usage hint naming the arguments the template places.
///
/// Positions are listed up to the highest one used, since a gap still
/// consumes an argument. Past three they collapse to `[$1] … [$n]` so a
/// stray `$100` cannot flood the row. All are optional because a missing
/// argument expands to nothing.
pub fn usage(command_name: &str, template: &str) -> String {
    const LISTED_POSITIONS: usize = 3;
    let mut highest = 0;
    let mut all = false;
    for placeholder in placeholders(template) {
        match placeholder {
            Placeholder::All => all = true,
            Placeholder::Position(position) => highest = highest.max(position),
        }
    }
    let mut usage = format!("/{command_name}");
    if highest == 0 && !all {
        usage.push_str(" [text]");
        return usage;
    }
    if highest <= LISTED_POSITIONS {
        for position in 1..=highest {
            usage.push_str(&format!(" [${position}]"));
        }
    } else {
        usage.push_str(&format!(" [$1] … [${highest}]"));
    }
    if all {
        usage.push_str(" [arguments]");
    }
    usage
}

fn placeholders(template: &str) -> impl Iterator<Item = Placeholder> + '_ {
    template
        .match_indices('$')
        .filter_map(|(index, _)| placeholder(&template[index + 1..]))
        .map(|(placeholder, _)| placeholder)
}

enum Placeholder {
    /// `$ARGUMENTS`: all trailing text.
    All,
    /// `$1`..`$n`: one argument, counting from 1.
    Position(usize),
}

/// The placeholder right after a `$`, with its byte length (excluding `$`).
fn placeholder(after_dollar: &str) -> Option<(Placeholder, usize)> {
    const ALL: &str = "ARGUMENTS";
    if after_dollar.starts_with(ALL) {
        return Some((Placeholder::All, ALL.len()));
    }
    let digits = after_dollar.bytes().take_while(u8::is_ascii_digit).count();
    match after_dollar[..digits].parse::<usize>() {
        Ok(position) if position > 0 => Some((Placeholder::Position(position), digits)),
        _ => None,
    }
}

/// Splits arguments on whitespace. Double quotes group a value with spaces and
/// are removed; single quotes stay literal so apostrophes in prose survive. An
/// unclosed quote runs to the end of the text.
fn split_arguments(text: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut in_argument = false;
    let mut quoted = false;
    for ch in text.chars() {
        if ch == '"' {
            quoted = !quoted;
            in_argument = true;
        } else if ch.is_whitespace() && !quoted {
            if in_argument {
                arguments.push(std::mem::take(&mut current));
                in_argument = false;
            }
        } else {
            current.push(ch);
            in_argument = true;
        }
    }
    if in_argument {
        arguments.push(current);
    }
    arguments
}

#[cfg(test)]
#[path = "prompt_templates_tests.rs"]
mod tests;
