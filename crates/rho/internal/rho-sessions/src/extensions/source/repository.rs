//! Extension-specific shorthand and repository selectors. Never reflect an
//! unvalidated URL in an error: even a malformed one may contain a token.

use anyhow::{bail, ensure, Context, Result};
use url::Url;

use super::valid_name;

const DEFAULT_REPOSITORY: &str = "https://github.com/matthewyjiang/rho-extensions";

pub(super) fn parse<'a>(
    source: &'a str,
    path: Option<&'a str>,
    git_ref: Option<&str>,
) -> Result<(String, Option<&'a str>)> {
    if let Some(git_ref) = git_ref {
        ensure!(
            !git_ref.is_empty()
                && !git_ref.starts_with(['-', '+', '^'])
                && !git_ref.contains([':', '*', '?', '[', '\\', '~'])
                && !git_ref.chars().any(|c| c.is_control() || c.is_whitespace()),
            "expected a Git branch, tag or commit"
        );
    }
    let (url, name) = if source.contains("://") || source.starts_with("git@") {
        (repository_url(source)?, None)
    } else {
        let parts: Vec<_> = source.split('/').collect();
        let shorthand = parts.iter().all(|part| {
            valid_name(part)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        });
        ensure!(shorthand,
            "expected an extension name, owner/repo[/name], Git URL or local path starting with ./, ../ or /");
        match parts.as_slice() {
            [name] => (DEFAULT_REPOSITORY.to_owned(), Some(*name)),
            [owner, repo] | [owner, repo, _] => (
                format!("https://github.com/{owner}/{repo}"),
                parts.get(2).copied(),
            ),
            _ => bail!("expected owner/repo or owner/repo/name"),
        }
    };
    ensure!(
        name.is_none() || path.is_none(),
        "the source already names an extension; omit --path"
    );
    if let Some(path) = path {
        ensure!(
            path.split('/').all(valid_name),
            "expected a relative extension path without . or .."
        );
    }
    Ok((url, name.or(path)))
}

fn repository_url(source: &str) -> Result<String> {
    const INVALID: &str = "expected a Git repository URL without credentials, query or fragment";
    ensure!(
        !source.contains(['?', '#', '\\'])
            && !source.chars().any(|c| c.is_control() || c.is_whitespace()),
        "{INVALID}"
    );
    // Parse scp syntax as SSH, but keep its home-relative path semantics in Git.
    let spelling = if let Some(scp) = source.strip_prefix("git@") {
        let (host, path) = scp.split_once(':').context(INVALID)?;
        ensure!(!host.contains(['@', '/']) && !host.is_empty(), "{INVALID}");
        format!("ssh://git@{host}/{path}")
    } else {
        source.to_owned()
    };
    let url = Url::parse(&spelling).ok().context(INVALID)?;
    let (scheme, rest) = spelling.split_once("://").context(INVALID)?;
    let (authority, path) = rest.split_once('/').context(INVALID)?;
    ensure!(
        matches!(scheme, "http" | "https" | "git" | "ssh" | "file")
            && if scheme == "file" {
                authority.is_empty()
            } else {
                !authority.is_empty() && url.has_host()
            }
            && url.password().is_none()
            && (!authority.contains('@')
                || (scheme == "ssh" && authority.starts_with("git@") && url.username() == "git"))
            && !path.is_empty(),
        "{INVALID}"
    );
    ensure!(
        !matches!(scheme, "http" | "https")
            || !path
                .split('/')
                .skip(2)
                .any(|part| matches!(part, "tree" | "blob")),
        "use the repository URL with --ref and --path, not a tree or blob link"
    );
    Ok(source.to_owned())
}
