use pretty_assertions::assert_eq;

use super::*;
use crate::git::test_git::git;

/// A plan that clones, in place of GitHub's, a repository in `folder` whose
/// file `a.txt` has the link `link` to it, and `later` too on the branch
/// `side`, which the plan checks out. It clones below `store`, for someone
/// whose own Git settings have links on and a hook that writes `hook-ran`
/// into `folder`.
fn plan(folder: &std::path::Path, store: PathBuf) -> GitHubClonePlan {
    let repository = folder.join("repository");
    std::fs::create_dir(&repository).unwrap();
    git(&repository, &["init", "-q", "-b", "main"]);
    std::fs::write(repository.join("a.txt"), "hello").unwrap();
    std::fs::write(repository.join("to"), "a.txt").unwrap();
    let to = git(&repository, &["hash-object", "-w", "to"]);
    // Records a link without making one, which takes a privilege on Windows.
    let commit_link = |name: &str| {
        let link = format!("120000,{to},{name}");
        git(
            &repository,
            &["update-index", "--add", "--cacheinfo", &link],
        );
        git(&repository, &["commit", "-qm", name]);
    };
    git(&repository, &["add", "a.txt"]);
    commit_link("link");
    git(&repository, &["branch", "side"]);
    git(&repository, &["symbolic-ref", "HEAD", "refs/heads/side"]);
    commit_link("later");
    git(&repository, &["symbolic-ref", "HEAD", "refs/heads/main"]);

    let settings = folder.join("gitconfig");
    let hooks = folder.join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    #[cfg(unix)]
    rho_tui_pty::write_program(
        &hooks.join("post-checkout"),
        &format!("#!/bin/sh\n: > '{}'\n", folder.join("hook-ran").display()),
    );
    let text = format!(
        "[core]\n\tsymlinks = true\n\thooksPath = {:?}\n",
        hooks.to_str().unwrap()
    );
    std::fs::write(&settings, text).unwrap();
    let settings = settings.to_str().unwrap().to_owned();
    let variables = std::env::vars()
        .filter(|(name, _)| !name.starts_with("GIT_"))
        .chain([("GIT_CONFIG_GLOBAL".to_owned(), settings)]);
    let environment = ProcessEnvironment::Explicit {
        variables: variables.collect(),
    };

    let target = github::parse_url("https://github.com/o/r/blob/side/a.txt").unwrap();
    let mut plan = GitHubClonePlan::new(
        String::new(),
        target,
        GitHubCloneConfig {
            response_id: "response".to_owned(),
            target_index: 0,
            working_directory: folder.to_path_buf(),
            max_output_bytes: 1_000,
            process_environment: environment.clone(),
            store: WebAccessStore::with_root(store),
        },
    )
    .unwrap();
    plan.processes = process_plan(
        folder,
        repository.to_str().unwrap(),
        &plan.local_path,
        plan.target.ref_name.as_deref(),
        1_000,
        environment,
    );
    plan
}

// Covers: a clone looked for in another folder than Git put it in, or not
// read, when rho's own folder is relative or has a `..`.
// Owner: fetch_content's clone.
#[tokio::test]
async fn a_clone_below_a_relative_folder_is_read() {
    let folder = tempfile::tempdir().unwrap();
    // Relative to where the tests run, which is not where Git runs.
    let store = tempfile::tempdir_in(".").unwrap();
    let name = std::path::Path::new(store.path().file_name().unwrap());
    let plan = plan(folder.path(), name.join("..").join(name));

    let fetched = plan.execute(/*github_token*/ None).await.unwrap();

    assert_eq!(fetched.content, "hello");
}

// Covers: a cloned repository's links created on Windows, by the clone or by
// the checkout of a branch, or not created elsewhere.
// Owner: fetch_content's clone.
#[tokio::test]
async fn a_clone_has_links_except_on_windows() {
    let folder = tempfile::tempdir().unwrap();
    let plan = plan(folder.path(), folder.path().join("store"));
    let clone = plan.local_path.clone();

    plan.execute(/*github_token*/ None).await.unwrap();

    let is_link = |name| clone.join(name).symlink_metadata().unwrap().is_symlink();
    assert_eq!([is_link("link"), is_link("later")], [cfg!(not(windows)); 2]);
}

// Covers: the person's own Git hooks running on a repository someone else
// wrote, at the clone or at the checkout of a branch.
// Owner: fetch_content's clone.
#[cfg(unix)]
#[tokio::test]
async fn a_clone_runs_no_hook_of_the_persons() {
    let folder = tempfile::tempdir().unwrap();
    let plan = plan(folder.path(), folder.path().join("store"));

    plan.execute(/*github_token*/ None).await.unwrap();

    assert!(!folder.path().join("hook-ran").exists());
}
