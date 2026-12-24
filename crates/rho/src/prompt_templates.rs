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
    Definitions::find(Some(cwd), home, configured).templates()
}

/// Every prompt template a session finds, used or not.
pub(crate) struct Definitions {
    /// Lowest precedence first.
    all: Vec<Definition>,
    /// The index in `all` of the usable definition that wins each name, by
    /// the name in lower case.
    used: BTreeMap<String, usize>,
    /// Why the global folder could not be read, when it is there and could
    /// not. A session goes without it.
    pub(crate) unread: Option<io::Error>,
}

/// One prompt template, as its file or `config.toml` holds it.
pub(crate) struct Definition {
    /// What follows `/prompt:`, whether or not rho can use it.
    pub(crate) name: String,
    pub(crate) origin: Origin,
    pub(crate) contents: Contents,
    /// Why rho skips it, when it does.
    skipped: Option<String>,
}

/// Whether a session uses a definition.
pub(crate) enum Standing<'a> {
    Used,
    /// This one wins its name, ignoring case.
    Overridden(&'a Definition),
    /// rho cannot use it, for this reason.
    Skipped(&'a str),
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
        let folders: Vec<PathBuf> = global
            .clone()
            .into_iter()
            .chain(
                cwd.map(crate::workspace::project_ancestor_dirs)
                    .unwrap_or_default()
                    .into_iter()
                    .rev()
                    .map(|dir| dir.join(".rho").join("prompts")),
            )
            .collect();
        // A session in the home, or below it in one repository, finds the
        // global folder again as a project's: only the last counts.
        let last_global = folders.iter().rposition(|folder| is_global(folder));

        let mut found = Self {
            all: Vec::new(),
            used: BTreeMap::new(),
            unread: None,
        };
        for (index, folder) in folders.iter().enumerate() {
            let (folder, origin): (_, fn(PathBuf) -> Origin) = match &global {
                Some(_) if is_global(folder) && last_global != Some(index) => continue,
                // By its own path, also when a project's link led to it.
                Some(global) if last_global == Some(index) => (global, Origin::Global),
                _ => (folder, Origin::Project),
            };
            let paths = match template_paths(folder) {
                Ok(paths) => paths,
                Err(error) => {
                    if last_global == Some(index) && error.kind() != io::ErrorKind::NotFound {
                        found.unread = Some(error);
                    }
                    continue;
                }
            };
            for path in paths {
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

    /// Each definition, lowest precedence first, with whether it is used.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Definition, Standing<'_>)> {
        self.all.iter().enumerate().map(|(index, definition)| {
            let standing = match &definition.skipped {
                Some(reason) => Standing::Skipped(reason),
                None => match self.used[&definition.name.to_ascii_lowercase()] {
                    winner if winner == index => Standing::Used,
                    winner => Standing::Overridden(&self.all[winner]),
                },
            };
            (definition, standing)
        })
    }

    /// The templates in use, as a session expands them.
    fn templates(&self) -> PromptTemplates {
        self.iter()
            .filter(|(_, standing)| matches!(standing, Standing::Used))
            .filter_map(|(definition, _)| {
                let Contents::Text(text) = &definition.contents else {
                    return None;
                };
                let text = match definition.origin {
                    Origin::Config => text,
                    // A file's without the whitespace around it.
                    Origin::Global(_) | Origin::Project(_) => text.trim(),
                };
                Some((definition.name.clone(), text.to_owned()))
            })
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
            Contents::Text(text) => validate_entry(&name, text).err(),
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

/// The template files of `root` in path order, one that cannot be read, as a
/// link that leads nowhere, included.
fn template_paths(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = std::fs::read_dir(root)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| file_template_name(path).is_some())
        .filter(|path| std::fs::metadata(path).map_or(true, |metadata| metadata.is_file()))
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

/// The first of some templates that may not be defined, and why.
#[derive(Debug)]
pub(crate) struct Misfit {
    /// What the file calls it, which may itself be what is wrong.
    pub(crate) name: String,
    /// Never quotes the template, nor a name that is what is wrong.
    pub(crate) reason: String,
}

pub(crate) fn validate(templates: &PromptTemplates) -> Result<(), Misfit> {
    let mut names = BTreeSet::new();
    for (name, template) in templates {
        let misfit = |reason| Misfit {
            name: name.clone(),
            reason,
        };
        validate_entry(name, template).map_err(misfit)?;
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(misfit(format!(
                "prompt template name '/{name}' conflicts with another template name (names are case-insensitive)"
            )));
        }
    }
    Ok(())
}

/// Whether a template file or `config.toml` may define `name` as `template`.
pub(crate) fn validate_entry(name: &str, template: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
    {
        return Err(
            "invalid prompt template name: use only letters, numbers, '-' and '_'".to_owned(),
        );
    }
    if crate::commands::COMMANDS
        .iter()
        .any(|command| command.name.eq_ignore_ascii_case(name))
    {
        return Err(format!(
            "prompt template '/{name}' conflicts with a built-in command"
        ));
    }
    if template.trim().is_empty() {
        return Err(format!("prompt template '/{name}' cannot be empty"));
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
