use std::path::Path;

pub(super) fn git_branch(cwd: &Path) -> Option<String> {
    let git_dir = cwd.ancestors().find_map(rho_git::git::git_dir_at)?;
    let head = rho_git::git::read_small(&git_dir.join("HEAD"))?;
    let head = head.trim();
    head.strip_prefix("ref: refs/heads/")
        .map(ToString::to_string)
        .or_else(|| head.get(..7).map(ToString::to_string))
}
