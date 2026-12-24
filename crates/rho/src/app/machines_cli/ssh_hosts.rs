//! The hosts a person named in their ssh config, to pick one from.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// How deep `Include` may nest, as in ssh itself (`READCONF_MAX_DEPTH`).
const MAX_DEPTH: usize = 16;

/// Each host `~/.ssh/config` under `home`, and the files it includes, names
/// literally, in order, once.
pub(crate) fn ssh_hosts(home: &Path) -> Vec<String> {
    let mut hosts = Vec::new();
    read(&home.join(".ssh/config"), home, &mut hosts, 0);
    hosts
}

/// Whether `text` can be the host ssh is asked for. What starts with `-`
/// would be an option, and a name with a space or a line break could look
/// like more than a name where a person is asked about the host.
pub(crate) fn is_host(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && !text.contains(|c: char| c.is_whitespace() || c.is_control())
}

fn read(file: &Path, home: &Path, hosts: &mut Vec<String>, depth: usize) {
    let Ok(text) = fs::read_to_string(file) else {
        return;
    };
    for line in text.lines() {
        let line = line.trim_start();
        let Some(end) = line.find(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let (keyword, rest) = line.split_at(end);
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        let Ok(words) = shell_words::split(rest) else {
            continue;
        };
        if keyword.eq_ignore_ascii_case("host") {
            for word in words {
                // A pattern names no one host.
                if is_host(&word)
                    && !word.contains(['*', '?', '!'])
                    && !word.starts_with('#')
                    && !hosts.contains(&word)
                {
                    hosts.push(word);
                }
            }
        } else if keyword.eq_ignore_ascii_case("include") && depth < MAX_DEPTH {
            for word in words {
                for file in included(&word, home) {
                    read(&file, home, hosts, depth + 1);
                }
            }
        }
    }
}

/// The files `Include word` names, a `*` only in its last part.
fn included(word: &str, home: &Path) -> Vec<PathBuf> {
    let path = match word.strip_prefix("~/") {
        Some(under) => home.join(under),
        // Relative to ~/.ssh; an absolute one replaces it.
        None => home.join(".ssh").join(word),
    };
    let name = path.file_name().and_then(|name| name.to_str());
    let Some((start, end)) = name.and_then(|name| name.split_once('*')) else {
        return vec![path];
    };
    let entries = path.parent().and_then(|folder| fs::read_dir(folder).ok());
    let mut files: Vec<PathBuf> = entries
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.len() >= start.len() + end.len()
                    && name.starts_with(start)
                    && name.ends_with(end)
                    && !name.starts_with('.')
            })
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

#[cfg(test)]
#[path = "ssh_hosts_tests.rs"]
mod tests;
