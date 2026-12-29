use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        ForgeKind, ForgePullRequestAction, ForgeSource, ForgeState, GhAccount, GhAuth, GhFoundBy,
        GhState, GhTokenSource, HostPath, ListedForge, PullRequestId, PullRequestMergeMethod,
    },
    ErrorCode,
};

use super::*;
use crate::{
    app::{daemon_host::machine_test_support::*, pull_requests::GH_ACTIONS},
    config::ForgesConfig,
};
use rho_tui_pty::write_program;

/// A `gh` at `path` that prints its version as a real one does, and, for
/// `gh auth status --json hosts`, `auth`, which holds no `'`, exiting
/// `exit`, as a real one exits 1 when an account fails. It runs shell
/// builtins alone, so it needs no `PATH`.
fn fake_gh(path: &Path, auth: &str, exit: u8) {
    write_program(
        path,
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  --version) echo 'gh version 2.99.0 (2026-09-01)'; echo 'https://github.com/cli/cli/releases/tag/v2.99.0' ;;\n  'auth status --json hosts') printf '%s\\n' '{auth}'; exit {exit} ;;\n  *) exit 9 ;;\nesac\n"
        ),
    );
}

/// What `status` answers with `gh` set as `setting`, on `machine`.
async fn status_of(machine: &Machine, setting: Option<&str>) -> GhStatus {
    machine
        .status(caller(), ForgeStatusParams::new(setting.map(str::to_owned)))
        .await
        .unwrap()
}

/// A `gh` found as `found_by` at `path`, in `state`.
fn found(found_by: GhFoundBy, path: &Path, state: GhState) -> GhStatus {
    GhStatus::Found {
        found_by,
        path: host(path),
        state,
    }
}

// Covers: `status` finds the gh a person set as their login's shell would:
// a bare name on the login's PATH, `~/` and other relative paths from the
// home, an empty setting as none; without one, gh on the login's PATH, and
// none at all when the login's PATH and home hold none, whatever the
// daemon's own environment holds, without asking the login shell, whose
// own PATH that is. A path with no program, a gh whose
// `--version` fails, and one too old to list its accounts as JSON are
// broken, with why.
// Owner: daemon host calls.
#[tokio::test]
async fn status_finds_gh_as_the_login_would() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (bin, home, empty) = (dir.join("bin"), dir.join("home"), dir.join("empty"));
    let tools = home.join("tools");
    for folder in [&bin, &tools, &empty] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let on_path = bin.join("gh");
    let in_home = tools.join("gh");
    fake_gh(&on_path, r#"{"hosts":{}}"#, 0);
    fake_gh(&in_home, r#"{"hosts":{}}"#, 0);
    let failing = dir.join("failing-gh");
    write_program(
        &failing,
        "#!/bin/sh\necho 'gh: cannot execute' >&2\nexit 2\n",
    );
    let old = dir.join("old-gh");
    write_program(
        &old,
        "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'gh version 1.9.0'; exit 0; }\necho 'unknown flag: --json' >&2\nexit 1\n",
    );
    let (bin_var, home_var) = (bin.display().to_string(), home.display().to_string());
    let machine = machine_in(&[("PATH", bin_var.as_str()), ("HOME", home_var.as_str())]);
    let ready = || GhState::Ready {
        version: "2.99.0".to_owned(),
        accounts: Vec::new(),
    };
    let broken = |why: &str| GhState::Broken {
        why: why.to_owned(),
    };
    let cases: [(Option<&str>, GhStatus); 8] = [
        (None, found(GhFoundBy::Path, &on_path, ready())),
        (Some(""), found(GhFoundBy::Path, &on_path, ready())),
        (Some("gh"), found(GhFoundBy::Setting, &on_path, ready())),
        (
            Some("~/tools/gh"),
            found(GhFoundBy::Setting, &in_home, ready()),
        ),
        (
            Some("tools/gh"),
            found(GhFoundBy::Setting, &in_home, ready()),
        ),
        (
            Some("~/tools/nothing"),
            found(
                GhFoundBy::Setting,
                &tools.join("nothing"),
                broken("There's no program there."),
            ),
        ),
        (
            failing.to_str(),
            found(GhFoundBy::Setting, &failing, broken("gh: cannot execute")),
        ),
        (
            old.to_str(),
            found(
                GhFoundBy::Setting,
                &old,
                broken(crate::app::pull_requests::provider::status::TOO_OLD),
            ),
        ),
    ];
    for (setting, expected) in cases {
        assert_eq!(status_of(&machine, setting).await, expected, "{setting:?}");
    }

    // A login shell that would find gh, and says it was asked.
    let shell = dir.join("login-sh");
    let asked = dir.join("asked");
    write_program(
        &shell,
        &format!(
            "#!/bin/sh\n: > '{}'\necho '{}'\n",
            asked.display(),
            on_path.display()
        ),
    );
    let (empty_var, shell_var) = (empty.display().to_string(), shell.display().to_string());
    let bare = machine_in(&[
        ("PATH", empty_var.as_str()),
        ("HOME", home_var.as_str()),
        ("SHELL", shell_var.as_str()),
    ]);
    assert_eq!(status_of(&bare, None).await, GhStatus::Missing);
    assert!(!asked.exists(), "the login shell was asked");
}

// Covers: `status` lists each account `gh auth status --json hosts` names,
// by host, though gh exits 1 when one fails: signed in with its details; a
// token the forge refused, said for people rather than as gh's raw 401; and
// a forge gh couldn't reach, in gh's first line. Where each token comes
// from reads as the keyring, a variable or a file, and empty scopes as
// none.
// Owner: daemon host calls.
#[tokio::test]
async fn status_lists_each_account_as_gh_does() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    // Real `gh auth status --json hosts` accounts, from rho-ui's tests.
    let auth = r#"{"hosts":{
            "github.com":[{"state":"success","active":true,"host":"github.com","login":"octocat","tokenSource":"/home/me/.config/gh/hosts.yml","scopes":"repo, workflow","gitProtocol":"ssh"}],
            "ghe.example.com":[{"state":"error","error":"non-200 OK status code: 401 Unauthorized body: \"{}\"","active":true,"host":"ghe.example.com","login":"","tokenSource":"GH_TOKEN","gitProtocol":"https"}],
            "z.example.com":[{"state":"error","error":"Get \"https://z.example.com/\": dial tcp: connection refused\nretry later","active":false,"host":"z.example.com","login":"octocat","tokenSource":"keyring","scopes":""}]
        }}"#;
    let gh = dir.join("gh");
    fake_gh(&gh, auth, 1);

    let answered = status_of(&machine_in(&[]), gh.to_str()).await;

    let accounts = vec![
        GhAccount::new(
            "ghe.example.com",
            "",
            true,
            GhAuth::Refused {
                why: "GitHub refused its token.".to_owned(),
            },
        )
        .with_details(
            Some("https".to_owned()),
            Some(GhTokenSource::Variable {
                name: "GH_TOKEN".to_owned(),
            }),
            None,
        ),
        GhAccount::new("github.com", "octocat", true, GhAuth::SignedIn).with_details(
            Some("ssh".to_owned()),
            Some(GhTokenSource::File {
                path: HostPath::new("/home/me/.config/gh/hosts.yml"),
            }),
            Some("repo, workflow".to_owned()),
        ),
        GhAccount::new(
            "z.example.com",
            "octocat",
            false,
            GhAuth::Unreachable {
                why: "Get \"https://z.example.com/\": dial tcp: connection refused".to_owned(),
            },
        )
        .with_details(None, Some(GhTokenSource::Keyring), None),
    ];
    let state = GhState::Ready {
        version: "2.99.0".to_owned(),
        accounts,
    };
    assert_eq!(answered, found(GhFoundBy::Setting, &gh, state));
}

/// The pull request the act tests act on.
/// A custom action, which only an adapter offers.
fn custom() -> ForgePullRequestAction {
    ForgePullRequestAction::Custom {
        id: "merge_when_green".to_owned(),
        head_oid: None,
    }
}

fn pull_request(number: u32) -> PullRequestId {
    PullRequestId::new("github.com", "acme", "rho", number)
}

// Covers: `act` runs `gh pr` on the pull request by its host and
// repository, each value after `=` so one starting with `-` is no option;
// a comment's text goes whole on gh's input, though it starts with `-` or
// is longer than Linux takes as one argument; a merge happens only at the
// whole head commit the person saw and never deletes the branch. gh runs
// with the login's environment alone and never prompting. When gh fails,
// the call fails with gh's first line, less its `gh: `, or its status when
// it said nothing; an action or merge method the daemon doesn't know, a
// head that isn't a whole commit id, and a relative gh are refused before
// gh runs.
// Owner: daemon host calls.
#[tokio::test]
async fn act_runs_gh_on_the_repository_and_says_why_it_failed() {
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    let (args, env, body) = (
        dir.path().join("args"),
        dir.path().join("env"),
        dir.path().join("body"),
    );
    // Pull request 1 takes the action, 2 fails as GitHub refusing a
    // comment does, and 3 fails saying nothing.
    write_program(
        &gh,
        &format!(
            "#!/bin/sh\nprintf '%s\\0' \"$@\" > '{args}'\nprintf '%s %s %s' \"${{GH_PROMPT_DISABLED-}}\" \"${{RHO_LOGIN-}}\" \"${{HOME-unset}}\" > '{env}'\n[ \"$2\" = comment ] && cat > '{body}'\ncase $3 in\n  2) printf '\\ngh: GraphQL: Could not add comment (addComment)\\n' >&2; exit 1 ;;\n  3) exit 4 ;;\nesac\nexit 0\n",
            args = args.display(),
            env = env.display(),
            body = body.display(),
        ),
    );
    // `cat` is on this PATH.
    let machine = machine_in(&[("RHO_LOGIN", "yes"), ("PATH", "/usr/bin:/bin")]);
    let act = |number: u32, action: ForgePullRequestAction| {
        let params = ForgePullRequestActParams::new(host(&gh), pull_request(number), action);
        machine.act(caller(), params)
    };
    let ran = || {
        let args = std::fs::read(&args).unwrap();
        let args = String::from_utf8(args).unwrap();
        args.split_terminator('\0')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let repo = "--repo=github.com/acme/rho";
    let comment = |body: &str| ForgePullRequestAction::Comment {
        body: body.to_owned(),
    };
    let merge_at = |method, head_oid: &str| ForgePullRequestAction::Merge {
        method,
        head_oid: head_oid.to_owned(),
    };
    let merge = |method| merge_at(method, "4b825dc642cb6eb9a060e54bf8d69288fbee4904");

    // Past Linux's 128 KiB for one argument (MAX_ARG_STRLEN), and past a
    // 64 KiB pipe, which gh reads as it is written.
    let long = format!("-x\n{}", "é".repeat(100 << 10));
    act(1, comment(&long)).await.unwrap();
    assert_eq!(ran(), ["pr", "comment", "1", repo, "--body-file=-"]);
    assert_eq!(std::fs::read_to_string(&body).unwrap(), long);
    assert_eq!(std::fs::read_to_string(&env).unwrap(), "1 yes unset");
    act(1, merge(PullRequestMergeMethod::Squash)).await.unwrap();
    assert_eq!(
        ran(),
        [
            "pr",
            "merge",
            "1",
            repo,
            "--squash",
            "--match-head-commit=4b825dc642cb6eb9a060e54bf8d69288fbee4904"
        ]
    );
    act(1, ForgePullRequestAction::Draft).await.unwrap();
    assert_eq!(ran(), ["pr", "ready", "1", repo, "--undo"]);

    let refused = act(2, comment("hi")).await.unwrap_err();
    assert_eq!(
        (refused.code, refused.message.as_str()),
        (
            ErrorCode::HostCallFailed.code(),
            "GraphQL: Could not add comment (addComment)"
        )
    );
    let silent = act(3, ForgePullRequestAction::Ready).await.unwrap_err();
    assert_eq!(silent.message, "gh exited with status 4 and said nothing.");

    let sha256 = "a".repeat(64);
    act(1, merge_at(PullRequestMergeMethod::Rebase, &sha256))
        .await
        .unwrap();
    let at_head = format!("--match-head-commit={sha256}");
    assert_eq!(
        ran(),
        ["pr", "merge", "1", repo, "--rebase", at_head.as_str()]
    );

    std::fs::remove_file(&args).unwrap();
    let unknown = [
        act(1, merge(PullRequestMergeMethod::Unknown)).await,
        act(1, ForgePullRequestAction::Unknown).await,
        act(1, custom()).await,
        act(1, merge_at(PullRequestMergeMethod::Squash, "4b825dc")).await,
        act(1, merge_at(PullRequestMergeMethod::Squash, "--admin")).await,
        act(1, merge_at(PullRequestMergeMethod::Squash, &"g".repeat(40))).await,
        machine
            .act(
                caller(),
                ForgePullRequestActParams::new(
                    HostPath::new("gh"),
                    pull_request(1),
                    ForgePullRequestAction::Ready,
                ),
            )
            .await,
    ];
    for answer in unknown {
        let code = answer.map(|_| ()).map_err(|error| error.code);
        assert_eq!(code, Err(ErrorCode::InvalidParams.code()));
    }
    assert!(!args.exists(), "gh ran for an action it was refused");
}

/// `machine`, with `text` as its `[forges]`.
pub(super) fn with_config(machine: Machine, text: &str) -> Machine {
    let config: ForgesConfig = toml_edit::de::from_str(text).unwrap();
    let read = move || -> futures_util::future::BoxFuture<'static, _> {
        Box::pin(std::future::ready(config.clone()))
    };
    machine.with_forges(Box::new(read))
}

// Covers: `act_by_host` runs the gh that serves the pull request's host:
// its entry's; on github.com, and on a host that gh holds a sign-in for,
// the gh the login finds; and on any other host none, which it says, as it
// says when there is no gh to ask. The token gh prints to say it holds a
// sign-in reaches no answer. It refuses what `act` refuses.
// Owner: daemon host calls.
#[tokio::test]
async fn act_by_host_runs_the_gh_that_serves_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let (bin, args) = (dir.path().join("bin"), dir.path().join("args"));
    std::fs::create_dir(&bin).unwrap();
    // Each says which it is; both print a token for signed.example.com.
    let write = |path: &Path, name: &str| {
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = auth ]; then echo gho_secret; echo gho_secret >&2; [ \"$3\" = --hostname=signed.example.com ]; exit; fi\necho \"{name} $*\" > '{}'\n",
            args.display()
        );
        write_program(path, &script);
    };
    write(&bin.join("gh"), "login");
    let work = dir.path().join("gh-work");
    write(&work, "work");
    let machine = with_config(
        machine_in(&[("PATH", bin.to_str().unwrap())]),
        &format!("\"ghe.example.com\".gh = '{}'\n", work.display()),
    );
    let act = |host: &str, action| {
        let pull_request = PullRequestId::new(host, "acme", "rho", 7);
        machine.act_by_host(caller(), ForgeActParams::new(pull_request, action))
    };
    for (host, gh, repo) in [
        ("GHE.example.com", "work", "ghe.example.com"),
        ("github.com", "login", "github.com"),
        ("signed.example.com", "login", "signed.example.com"),
    ] {
        act(host, ForgePullRequestAction::Ready).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&args).unwrap(),
            format!("{gh} pr ready 7 --repo={repo}/acme/rho\n")
        );
    }

    std::fs::remove_file(&args).unwrap();
    let refused = act("other.example.com", ForgePullRequestAction::Ready).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code, ErrorCode::HostCallFailed.code());
    assert!(refused.message.contains("other.example.com"), "{refused:?}");
    assert!(!refused.message.contains("gho_secret"), "{refused:?}");
    for action in [ForgePullRequestAction::Unknown, custom()] {
        let unknown = act("github.com", action).await;
        assert_eq!(
            unknown.map_err(|error| error.code),
            Err(ErrorCode::InvalidParams.code())
        );
    }
    assert!(!args.exists(), "gh ran for an action it was refused");

    let without_gh = with_config(machine_in(&[]), "");
    let pull_request = PullRequestId::new("signed.example.com", "acme", "rho", 7);
    let params = ForgeActParams::new(pull_request, ForgePullRequestAction::Ready);
    let missing = without_gh.act_by_host(caller(), params).await.unwrap_err();
    assert_eq!(
        missing.message,
        "There's no gh on this machine to run for signed.example.com."
    );
}

fn missing_builtin(host: &str, name: &str, program: &str) -> ListedForge {
    ListedForge::new(
        host,
        name,
        ForgeKind::Adapter {
            program: HostPath::new(program),
        },
        ForgeSource::BuiltIn,
        ForgeState::Missing,
    )
}

/// The `gh` forge of `host`, found as `found` says, with its accounts
/// still to add.
fn gh_forge(
    host: &str,
    found: Option<(&Path, GhFoundBy)>,
    source: ForgeSource,
    state: ForgeState,
) -> ListedForge {
    let label = match host {
        "github.com" => "GitHub",
        _ => "GitHub Enterprise",
    };
    let kind = ForgeKind::Gh {
        program: found.map(|(gh, _)| self::host(gh)),
        found_by: found.map(|(_, found_by)| found_by),
    };
    ListedForge::new(host, label, kind, source, state).with_actions(GH_ACTIONS.to_vec())
}

/// The forges `list` answers on `machine`.
async fn listed(machine: &Machine) -> Vec<ListedForge> {
    let answered = machine.list(caller(), ForgeListParams::default()).await;
    answered.unwrap().forges
}

// Covers: `list` answers github.com first, then by host each with an entry
// or that gh holds a sign-in for, once each, with its own gh's state and
// its accounts alone. A host gh names but holds no sign-in for, as the one
// in GH_HOST, is left out, as `act_by_host` refuses it.
// Owner: daemon host calls.
#[tokio::test]
async fn list_answers_for_every_forge_by_host() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let account = |host: &str| {
        format!(r#""{host}":[{{"state":"success","active":true,"host":"{host}","login":"me"}}]"#)
    };
    let (github, signed) = (account("github.com"), account("signed.example.com"));
    let unsigned = account("unsigned.example.com");
    let gh = bin.join("gh");
    write_program(
        &gh,
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  --version) echo 'gh version 2.99.0' ;;\n  'auth status --json hosts') echo '{{\"hosts\":{{{github},{signed},{unsigned}}}}}' ;;\n  'auth status --json hosts --hostname=github.com') echo '{{\"hosts\":{{{github}}}}}' ;;\n  'auth token --hostname=signed.example.com') ;;\n  *) exit 9 ;;\nesac\n"
        ),
    );
    let failing = dir.path().join("failing-gh");
    write_program(
        &failing,
        "#!/bin/sh\necho 'gh: cannot execute' >&2\nexit 2\n",
    );
    let machine = with_config(
        machine_in(&[("PATH", bin.to_str().unwrap())]),
        &format!("\"z.example.com\".gh = '{}'\n", failing.display()),
    );

    let ready = || ForgeState::Ready {
        version: Some("2.99.0".to_owned()),
    };
    let me = |host: &str| vec![GhAccount::new(host, "me", true, GhAuth::SignedIn)];
    let on_path = Some((gh.as_path(), GhFoundBy::Path));
    let broken = ForgeState::Broken {
        why: "gh: cannot execute".to_owned(),
    };
    let set = Some((failing.as_path(), GhFoundBy::Setting));
    assert_eq!(
        listed(&machine).await,
        [
            gh_forge("github.com", on_path, ForgeSource::BuiltIn, ready())
                .with_accounts(me("github.com")),
            missing_builtin("codeberg.org", "Forgejo", "tea"),
            missing_builtin("git.cafe", "GitCafe", "cafe"),
            missing_builtin("gitea.com", "Gitea", "tea"),
            missing_builtin("gitlab.com", "GitLab", "glab"),
            gh_forge(
                "signed.example.com",
                on_path,
                ForgeSource::SignedIn,
                ready()
            )
            .with_accounts(me("signed.example.com")),
            gh_forge("z.example.com", set, ForgeSource::Config, broken),
        ]
    );
}

// Covers: a forge whose program never answers says so by the deadline, and
// neither hides the others nor fails the call.
// Owner: daemon host calls.
#[tokio::test(start_paused = true)]
async fn list_answers_though_a_forge_hangs() {
    let dir = tempfile::tempdir().unwrap();
    let hung = dir.path().join("hung-gh");
    // The shell itself becomes the sleep, so killing it ends it.
    write_program(&hung, "#!/bin/sh\nexec /bin/sleep 1000\n");
    // The others run no program, so the paused clock can't outrun them.
    let machine = with_config(
        machine_in(&[]),
        &format!(
            "\"a.example.com\".gh = '{}'\n\"z.example.com\".gh = '{}'\n",
            hung.display(),
            dir.path().join("gone").display()
        ),
    );

    let late = ForgeState::Broken {
        why: out_of_time().message,
    };
    let set = Some((hung.as_path(), GhFoundBy::Setting));
    let missing = |host, source| gh_forge(host, None, source, ForgeState::Missing);
    assert_eq!(
        listed(&machine).await,
        [
            missing("github.com", ForgeSource::BuiltIn),
            gh_forge("a.example.com", set, ForgeSource::Config, late),
            missing_builtin("codeberg.org", "Forgejo", "tea"),
            missing_builtin("git.cafe", "GitCafe", "cafe"),
            missing_builtin("gitea.com", "Gitea", "tea"),
            missing_builtin("gitlab.com", "GitLab", "glab"),
            missing("z.example.com", ForgeSource::Config),
        ]
    );
}

// Covers: an adapter's entry says what `describe` and `status` do: its name,
// version, accounts, a refused one with why, and actions; one whose program
// is missing, or whose variable is, says so in its own entry; one that is
// signed out, by an error or by naming no account, has an account refused in
// its own words if it gave any; none shows its arguments; and `act_by_host`
// acts through it.
// Owner: daemon host calls.
#[tokio::test]
async fn an_adapter_is_listed_and_acts_for_its_host() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = dir.path().join("adapter");
    write_program(
        &adapter,
        &format!(
            r#"#!/bin/sh
case "$1 $2" in
"--of=none status") echo '{{"accounts":[]}}' ;;
"--of=out status") echo '{{"error":{{"kind":"signed_out","message":"Set TOKEN."}}}}'; exit 1 ;;
*describe) echo '{{"protocol":1,"name":"Gitea","verbs":["status"],"actions":["comment"]}}' ;;
*status) echo '{{"version":"0.1","accounts":[{{"login":"ana"}},{{"login":"ben","active":false,"error":"Expired."}}]}}' ;;
*act) /bin/cat > '{}'; echo '{{}}' ;;
esac
"#,
            dir.path().join("acted").display()
        ),
    );
    let program = adapter.display();
    let machine = with_config(
        machine_in(&[
            ("HOME", dir.path().to_str().unwrap()),
            ("PATH", dir.path().to_str().unwrap()),
        ]),
        &format!(
            r#"
"a.example.com".command = ["{program}", "--of=in"]
"b.example.com".command = ["{program}", "--of=out"]
"b2.example.com".command = ["{program}", "--of=none"]
"c.example.com".command = ["no-such-adapter", "--secret"]
"d.example.com" = {{ command = ["{program}", "--of=in"], env_from_env = {{ TOKEN = "UNSET_TOKEN" }} }}
"#
        ),
    );

    let entry = |host: &str, label: &str, program: HostPath, state| {
        let kind = ForgeKind::Adapter { program };
        ListedForge::new(host, label, kind, ForgeSource::Config, state)
    };
    let found = || self::host(&adapter);
    let broken = |why: &str| ForgeState::Broken {
        why: why.to_owned(),
    };
    let comments = || vec![rho_protocol::methods::PullRequestActionKind::Comment];
    let refused = GhAuth::Refused {
        why: "Expired.".to_owned(),
    };
    let signed_out = GhAuth::Refused {
        why: "Set TOKEN.".to_owned(),
    };
    let no_account = GhAuth::Refused {
        why: "The adapter says it is signed out.".to_owned(),
    };
    let ready = ForgeState::Ready {
        version: Some("0.1".to_owned()),
    };
    let unset = "UNSET_TOKEN isn't set in your login environment, and the adapter needs it as TOKEN. Set it in a file your login shell reads.";
    assert_eq!(
        listed(&machine).await[1..],
        [
            entry("a.example.com", "Gitea", found(), ready)
                .with_accounts(vec![
                    GhAccount::new("a.example.com", "ana", true, GhAuth::SignedIn),
                    GhAccount::new("a.example.com", "ben", false, refused),
                ])
                .with_actions(comments()),
            entry(
                "b.example.com",
                "Gitea",
                found(),
                ForgeState::Ready { version: None }
            )
            .with_accounts(vec![GhAccount::new("b.example.com", "", true, signed_out)])
            .with_actions(comments()),
            entry(
                "b2.example.com",
                "Gitea",
                found(),
                ForgeState::Ready { version: None }
            )
            .with_accounts(vec![GhAccount::new("b2.example.com", "", true, no_account)])
            .with_actions(comments()),
            entry(
                "c.example.com",
                "Forge adapter",
                HostPath::new("no-such-adapter"),
                ForgeState::Missing,
            ),
            missing_builtin("codeberg.org", "Forgejo", "tea"),
            entry("d.example.com", "Forge adapter", found(), broken(unset)),
            missing_builtin("git.cafe", "GitCafe", "cafe"),
            missing_builtin("gitea.com", "Gitea", "tea"),
            missing_builtin("gitlab.com", "GitLab", "glab"),
        ]
    );

    let pull_request = PullRequestId::new("a.example.com", "a/b", "app", 7);
    let comment = ForgePullRequestAction::Comment {
        body: "Hi".to_owned(),
    };
    let params = ForgeActParams::new(pull_request, comment);
    machine.act_by_host(caller(), params).await.unwrap();
    let acted = std::fs::read(dir.path().join("acted")).unwrap();
    let acted: serde_json::Value = serde_json::from_slice(&acted).unwrap();
    assert_eq!(
        acted,
        serde_json::json!({
            "host": "a.example.com",
            "repo": { "owner": "a/b", "name": "app" },
            "number": 7,
            "action": { "kind": "comment", "body": "Hi" },
        })
    );
}
