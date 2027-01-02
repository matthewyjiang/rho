//! Tells a key a newer Rho wrote from a mistyped one.

use super::{path_starts_with, AnySetting, ConfigError, MODEL_LEAVES};
use crate::config::{ConfigDocument, ConfigWarning};

/// The keys in `doc` that no setting owns and that are not inside one of the
/// `tables` (dotted keys of hand-edited structured tables, or of settings
/// since removed): a warning for each, which for one in `renamed` (old dotted
/// key, new name) gives its new name, but an error for one a slip away from
/// a known key, which would otherwise drop that setting.
pub fn unknown_keys<S>(
    doc: &ConfigDocument,
    settings: &[&dyn AnySetting<S>],
    tables: &[&str],
    renamed: &[(&str, &'static str)],
) -> (Vec<ConfigWarning>, Vec<ConfigError>) {
    let (mut warnings, mut errors) = (Vec::new(), Vec::new());
    for path in doc.leaf_paths() {
        if tables.iter().any(|table| path_starts_with(&path, table))
            || settings.iter().any(|setting| setting.owns(&path))
        {
            continue;
        }
        let dotted = path.join(".");
        if let Some((_, name)) = renamed.iter().find(|(old, _)| *old == dotted) {
            let path = path.iter().map(String::as_str).collect::<Vec<_>>();
            warnings.push(ConfigWarning::RenamedKey {
                placed: doc.placed_name(&path, format!("`{dotted}`")),
                name,
            });
            continue;
        }
        let in_table = &path[..path.len() - 1];
        let leaves = MODEL_LEAVES
            .map(|leaf| [in_table, &[leaf.to_owned()][..]].concat())
            .into_iter()
            .filter(|leaf| settings.iter().any(|setting| setting.owns(leaf)));
        let known: Vec<Vec<String>> = settings
            .iter()
            .map(|setting| setting.key())
            .chain(tables.iter().copied())
            .map(|key| key.split('.').map(str::to_owned).collect())
            .chain(leaves)
            .collect();
        // `[model]` is no slip of `[models]`: both are known.
        let right = (0..=path.len())
            .rev()
            .find(|&len| known.iter().any(|key| key.starts_with(&path[..len])))
            .unwrap_or(0);
        let meant = known
            .iter()
            .find(|key| key.starts_with(&path[..right]) && is_slip(&path, key));
        let name = format!("unknown key `{dotted}`");
        let path = path.iter().map(String::as_str).collect::<Vec<_>>();
        match meant {
            Some(known) => {
                let reason = format!("{name}; did you mean `{}`?", known.join("."));
                errors.push(ConfigError::unkeyed(doc.placed_name(&path, reason)));
            }
            None => warnings.push(ConfigWarning::UnknownKey {
                placed: doc.placed_name(&path, name),
            }),
        }
    }
    (warnings, errors)
}

/// Whether `path` is `known`, or lies under it, but for up to two mistyped
/// letters, at most one in four of a name.
fn is_slip(path: &[String], known: &[String]) -> bool {
    if path.len() < known.len() {
        return false;
    }
    let mut slips = 0;
    for (typed, name) in path.iter().zip(known) {
        let here = strsim::damerau_levenshtein(typed, name);
        if here * 4 > name.len() {
            return false;
        }
        slips += here;
    }
    (1..=2).contains(&slips)
}
