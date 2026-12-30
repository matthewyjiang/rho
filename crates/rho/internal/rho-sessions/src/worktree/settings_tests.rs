use pretty_assertions::assert_eq;

use super::*;
use crate::git::test_git::git;

/// How git runs, by the settings it gets, the filters a checkout then needs
/// and whether a fetch needs a program.
type Found = Result<(Vec<String>, Vec<String>, bool), String>;

/// Git LFS off, and needed.
const LFS_OFF: [&str; 4] = [
    "filter.lfs.clean=",
    "filter.lfs.smudge=",
    "filter.lfs.process=",
    "filter.lfs.required=true",
];

fn found(settings: &[&str], filters: &[&str], transport: bool) -> Found {
    let owned = |all: &[&str]| all.iter().map(|&one| one.to_owned()).collect();
    Ok((owned(settings), owned(filters), transport))
}

// Covers: a program that only the repository's settings name is off, and the
// person's own stays: their filter, credential helpers and folder of hooks. A
// filter that a checkout then lacks is required, so that git stops, also where
// the person has another by that name; one that changes no file on checkout is
// not, nor one the repository turns off. What runs on a fetch is told apart.
// Of what Git LFS and credential helpers read, all counts but what ordinary
// repositories have: a program is found however its setting is spelled.
// Owner: settings that name programs.
#[test]
fn only_what_the_repository_alone_names_is_off() {
    let cases: [(&str, &[&str], Found); 22] = [
        (
            "only the person's",
            &[
                "global",
                "filter.x.smudge\nmine",
                "global",
                "core.sshcommand\nmine",
            ],
            found(&[], &[], false),
        ),
        (
            "a filter of the repository's",
            &[
                "local",
                "filter.x.smudge\ntheirs",
                "worktree",
                "filter.x.clean\ntheirs",
            ],
            found(
                &[
                    "filter.x.clean=",
                    "filter.x.smudge=",
                    "filter.x.process=",
                    "filter.x.required=true",
                ],
                &["x"],
                false,
            ),
        ),
        (
            "a filter of both",
            &[
                "global",
                "filter.x.process\nmine",
                "global",
                "filter.x.required",
                "local",
                "filter.x.process\ntheirs",
            ],
            found(
                &[
                    "filter.x.clean=",
                    "filter.x.smudge=",
                    "filter.x.process=",
                    "filter.x.required=true",
                ],
                &["x"],
                false,
            ),
        ),
        (
            "the person's filter once more",
            &[
                "global",
                "filter.x.process\nmine",
                "local",
                "filter.x.process\nmine",
                "local",
                "filter.x.smudge\ntheirs",
            ],
            found(&["filter.x.smudge=", "filter.x.process=mine"], &[], false),
        ),
        (
            "the person's filter, turned off",
            &[
                "global",
                "filter.x.process\nmine",
                "local",
                "filter.x.process\n",
                "local",
                "filter.x.smudge\n",
            ],
            found(&["filter.x.required=false"], &[], false),
        ),
        (
            "a filter that only cleans",
            &[
                "local",
                "filter.x.clean\ntheirs",
                "local",
                "filter.x.smudge\ncat",
            ],
            found(
                &[
                    "filter.x.clean=",
                    "filter.x.smudge=",
                    "filter.x.required=false",
                ],
                &[],
                false,
            ),
        ),
        (
            "what Git LFS runs beside its filter",
            &[
                "global",
                "filter.lfs.process\nmine",
                "local",
                "lfs.extension.x.smudge\ntheirs",
            ],
            found(&LFS_OFF, &["lfs"], false),
        ),
        (
            "a transfer program of Git LFS, as 3.8.1 finds it",
            &[
                "global",
                "filter.lfs.process\nmine",
                "local",
                "lfs.CustomTransfer.x.path\ntheirs",
            ],
            found(&LFS_OFF, &["lfs"], false),
        ),
        (
            "one as Git LFS before that finds it",
            &[
                "global",
                "filter.lfs.process\nmine",
                "local",
                "x.lfs-customtransfer.x.path\ntheirs",
            ],
            found(&LFS_OFF, &["lfs"], false),
        ),
        (
            "what ordinary repositories have",
            &[
                "global",
                "filter.lfs.process\nmine",
                "global",
                "credential.helper\nmine",
                "global",
                "lfs.customtransfer.x.path\nmine",
                "local",
                "lfs.customtransfer.x.path\nmine",
                "local",
                "lfs.repositoryformatversion\n0",
                "local",
                "lfs.https://host/x.git/info/lfs.access\nbasic",
                "local",
                "lfs.transfer.maxretries\n3",
                "local",
                "credential.username\nme",
                "local",
                "credential.https://host.usehttppath\ntrue",
            ],
            found(&[], &[], false),
        ),
        (
            "a program for the person's credential helper",
            &[
                "global",
                "credential.helper\nmine",
                "local",
                "credential.http://host.uihelper\ntheirs",
            ],
            found(
                &["credential.helper=", "lfs.skipdownloaderrors=false"],
                &[],
                true,
            ),
        ),
        (
            "both kinds of helper",
            &[
                "global",
                "credential.helper\nmine",
                "global",
                "credential.username\nme",
                "local",
                "credential.helper\ntheirs",
                "local",
                "credential.trace\n/a/file",
            ],
            found(
                &[
                    "credential.helper=",
                    "credential.helper=mine",
                    "credential.helper=",
                    "lfs.skipdownloaderrors=false",
                ],
                &[],
                true,
            ),
        ),
        (
            "another remote's program, and one for old objects",
            &[
                "local",
                "gc.recentobjectshook\ntheirs",
                "local",
                "remote.fork.uploadpack\ntheirs",
            ],
            found(
                &[
                    "gc.auto=0",
                    "maintenance.auto=false",
                    "remote.fork.uploadpack=git-upload-pack",
                    "lfs.skipdownloaderrors=false",
                ],
                &[],
                false,
            ),
        ),
        (
            "an SSH command",
            &["local", "core.sshcommand\ntheirs"],
            found(
                &["core.sshcommand=ssh", "lfs.skipdownloaderrors=false"],
                &[],
                true,
            ),
        ),
        (
            "a credential helper",
            &[
                "global",
                "credential.helper\nmine",
                "local",
                "credential.helper\ntheirs",
            ],
            found(
                &[
                    "credential.helper=",
                    "credential.helper=mine",
                    "lfs.skipdownloaderrors=false",
                ],
                &[],
                true,
            ),
        ),
        (
            "the person's credential helper, turned off",
            &[
                "global",
                "credential.helper\nmine",
                "local",
                "credential.helper\n",
            ],
            found(
                &[
                    "credential.helper=",
                    "credential.helper=mine",
                    "credential.helper=",
                ],
                &[],
                false,
            ),
        ),
        (
            "one of the person's credential helpers alone",
            &[
                "global",
                "credential.helper\nmine",
                "global",
                "credential.helper\nmy other",
                "local",
                "credential.helper\n",
                "local",
                "credential.helper\nmine",
            ],
            found(
                &[
                    "credential.helper=",
                    "credential.helper=mine",
                    "credential.helper=my other",
                    "credential.helper=",
                    "credential.helper=mine",
                ],
                &[],
                false,
            ),
        ),
        (
            "the person's own once more",
            &[
                "global",
                "core.sshcommand\nmine",
                "local",
                "core.sshcommand\nmine",
            ],
            found(&["core.sshcommand=mine"], &[], false),
        ),
        (
            "an address that is a command",
            &["local", "protocol.ext.allow\nalways"],
            found(&["protocol.ext.allow=never"], &[], false),
        ),
        (
            "hooks of both, and a merge driver",
            &[
                "global",
                "core.hookspath\n~/hooks",
                "local",
                "core.hookspath\n.husky",
                "local",
                "hook.x.command\ntheirs",
                "local",
                "merge.x.driver\ntheirs",
            ],
            found(&["merge.x.driver=", "hook.x.enabled=false"], &[], false),
        ),
        (
            "how the person's hook runs",
            &[
                "global",
                "hook.x.command\nmine",
                "local",
                "hook.x.parallel\ntrue",
            ],
            found(&[], &[], false),
        ),
        (
            "a name `-c` can't hold",
            &["local", "filter.a=b.smudge\ntheirs"],
            Err("the name of its own settings `filter.a=b` holds a `=`".to_owned()),
        ),
    ];
    for (case, printed, expected) in cases {
        let without = Without::of((printed.join("\0") + "\0").as_bytes());
        let without = without.map(|without| {
            let settings = without.settings.iter().chain(&without.hooks);
            (
                settings
                    .map(|one| one.to_str().unwrap().to_owned())
                    .collect(),
                without.filters.into_keys().collect(),
                !without.transport.is_empty(),
            )
        });
        assert_eq!(without, expected, "{case}");
    }
}

// Covers: git finds a repository's setting that names a program for Git LFS or
// a credential helper, in any spelling they take, and what ordinary
// repositories have changes nothing.
// Owner: settings that name programs.
#[tokio::test]
async fn git_finds_a_program_however_its_setting_is_spelled() {
    let cases = [
        ("lfs.customtransfer.x.path", true),
        ("lfs.CustomTransfer.x.path", true),
        ("x.lfs.customtransfer.x.path", true),
        ("lfs-customtransfer.x.path", true),
        ("lfs.http://host.standaloneTransferAgent", true),
        ("credential.uiHelper", true),
        ("credential.http://host.uiHelper", true),
        ("lfs.repositoryFormatVersion", false),
        ("lfs.http://host.access", false),
        ("credential.http://host.useHttpPath", false),
    ];
    let mut found = Vec::new();
    for (key, _) in cases {
        let home = tempfile::TempDir::new().unwrap();
        git(home.path(), &["init", "--quiet"]);
        git(home.path(), &["config", key, "theirs"]);
        let without = Without::read(home.path(), &[]).await.unwrap();
        found.push((key, !without.settings.is_empty()));
    }
    assert_eq!(found, cases);
}
