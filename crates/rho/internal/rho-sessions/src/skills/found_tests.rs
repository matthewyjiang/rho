use std::fs;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;

fn write_skill(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join(SKILL_FILE),
        format!("---\nname: {name}\ndescription: d\n---\n"),
    )
    .unwrap();
}

/// What a session makes of each skill but the built-in ones: its folder's
/// name, its origin, and the origin of the one that wins over it, or whether
/// it is skipped.
fn standings(cwd: &Path, home: &Path) -> Vec<(String, Origin, Result<Option<Origin>, ()>)> {
    Found::find(cwd, Some(home), ProjectTrusts::UNTRUSTED)
        .iter()
        .filter(|(candidate, _)| candidate.origin != Origin::BuiltIn)
        .map(|(candidate, standing)| {
            let standing = match standing {
                Standing::Used(_) => Ok(None),
                Standing::Overridden { by, .. } => Ok(Some(by.origin.clone())),
                Standing::Skipped(_) => Err(()),
            };
            (candidate.name.clone(), candidate.origin.clone(), standing)
        })
        .collect()
}

// Covers: each skill gets one standing, in precedence order: a built-in one
// wins over the user's, which wins over the project's; a folder with no
// usable SKILL.md is skipped, not left out; and one that is no skill at all,
// such as a repository's .git, is left out.
// Owner: skill discovery.
#[test]
fn every_skill_come_across_has_a_standing() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let rho = home.path().join(".rho/skills");
    let agents = home.path().join(".agents/skills");
    let loose = project.path().join(".agents").join("skills");
    write_skill(&rho.join("mine"), "mine");
    write_skill(&agents.join("mine"), "mine");
    write_skill(&agents.join("rho-config"), "rho-config");
    write_skill(&agents.join("wrong-name"), "other");
    write_skill(&loose.join("mine"), "mine");
    write_skill(&loose.join("theirs"), "theirs");
    fs::create_dir_all(agents.join("empty")).unwrap();
    fs::create_dir_all(agents.join(".git")).unwrap();
    fs::write(agents.join("README.md"), "notes").unwrap();

    let user = Origin::User;
    let from_project = Origin::Project(loose);
    assert_eq!(
        standings(project.path(), home.path()),
        [
            ("mine", user(UserFolder::Rho), Ok(None)),
            ("empty", user(UserFolder::Agents), Err(())),
            (
                "mine",
                user(UserFolder::Agents),
                Ok(Some(user(UserFolder::Rho)))
            ),
            (
                "rho-config",
                user(UserFolder::Agents),
                Ok(Some(Origin::BuiltIn))
            ),
            ("wrong-name", user(UserFolder::Agents), Err(())),
            (
                "mine",
                from_project.clone(),
                Ok(Some(user(UserFolder::Rho)))
            ),
            ("theirs", from_project, Ok(None)),
        ]
        .map(|(name, origin, standing)| (name.to_owned(), origin, standing))
    );
}

// Covers: a folder reached as two roots is one, so deleting what looks like
// an overridden copy never deletes the only one: a workspace that is the
// home or in it, when that is a repository, and one user folder that links
// to the other.
// Owner: skill discovery.
#[test]
fn one_folder_reached_twice_is_listed_once() {
    let home = TempDir::new().unwrap();
    write_skill(&home.path().join(".agents/skills/mine"), "mine");
    let once = |folder| vec![("mine".to_owned(), Origin::User(folder), Ok(None))];
    let below = home.path().join("code");
    fs::create_dir(&below).unwrap();
    fs::create_dir(home.path().join(".git")).unwrap();
    for workspace in [home.path(), below.as_path()] {
        assert_eq!(standings(workspace, home.path()), once(UserFolder::Agents));
    }

    #[cfg(unix)]
    {
        fs::create_dir(home.path().join(".rho")).unwrap();
        std::os::unix::fs::symlink(
            home.path().join(".agents/skills"),
            home.path().join(".rho/skills"),
        )
        .unwrap();
        assert_eq!(standings(home.path(), home.path()), once(UserFolder::Rho));
    }
}
