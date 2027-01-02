//! The built-in scripts, through fake CLIs that answer as the real ones do.
use pretty_assertions::assert_eq;
use rho_host_process::user_login::{Login, UserLogin};
use rho_protocol::methods::ForgeState;
use rho_sdk::SessionId;
use serde_json::{json, Value as Json};
use tempfile::TempDir;

use super::*;
use crate::{
    forge::{Forge, ForgeListing},
    gh::ReadError,
    model::{Batch, BranchId, FetchPlan, Found, Head, PrDetail, PrState, RepoId, Rollup},
    record::LinkOrigin,
    registry::ForgeRegistry,
    script::ScriptForge,
    service::PullRequests,
    LINKED_POLL,
};

/// A home whose `PATH` holds one fake CLI, and the forge of a host there.
struct Fixture {
    home: TempDir,
    forge: ScriptForge,
    login: Arc<UserLogin>,
    host: &'static str,
    cases: Vec<String>,
}

const LOGINS: &str = "login list --output json";

impl Fixture {
    fn new(host: &'static str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().to_str().unwrap().to_owned();
        let environment = [
            ("HOME", path.as_str()),
            ("PATH", &format!("{path}:/usr/bin:/bin")),
            ("GITEA_INSTANCE_URL", "https://other.invalid"),
            ("GITEA_TOKEN", "override"),
            ("HTTPS_PROXY", "http://proxy.invalid"),
            ("no_proxy", "localhost"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()));
        let login = Arc::new(UserLogin::given(environment.into_iter().collect()));
        let script = BUILT_IN
            .iter()
            .flat_map(|(name, source)| HostScript::read(name, source).unwrap())
            .find(|script| script.host == host)
            .unwrap();
        Self {
            forge: ScriptForge::scripted(script, Arc::clone(&login)),
            login,
            home,
            host,
            cases: Vec::new(),
        }
    }

    fn codeberg() -> Self {
        Self::new("codeberg.org").logins(json!([{"name": "work", "url": "https://codeberg.org/"}]))
    }

    fn logins(self, logins: Json) -> Self {
        self.answers(LOGINS, 0, "", &logins)
    }

    /// The CLI prints `body` and exits with `code` when run with `args`.
    fn answers(mut self, args: &str, code: i32, stderr: &str, body: &Json) -> Self {
        let file = format!("answer-{}", self.cases.len());
        std::fs::write(self.home.path().join(&file), body.to_string()).unwrap();
        self.cases.insert(
            0,
            format!("'{args}') echo '{stderr}' >&2; cat {file}; exit {code} ;;"),
        );
        let script = format!(
            "#!/bin/sh\n\
             echo \"$*\" >> asked\n\
             [ -z \"$GITEA_INSTANCE_URL$GITEA_TOKEN\" ] || exit 1\n\
             [ \"$HTTPS_PROXY\" = http://proxy.invalid ] && [ \"$no_proxy\" = localhost ] || exit 1\n\
             case \"$*\" in\n{}\n*) echo \"unexpected: $*\" >&2; exit 1 ;;\nesac\n",
            self.cases.join("\n")
        );
        let program = self.forge.named().to_string();
        rho_tui_pty::write_program(&self.home.path().join(program), &script);
        self
    }

    /// The Gitea API answers `body` at `path`.
    fn api(self, path: &str, status: &str, body: &Json) -> Self {
        let args = format!("api --login work --method GET --include {path}");
        self.answers(&args, 0, status, body)
    }

    fn cafe(self, path: &str, code: i32, body: &Json) -> Self {
        let args = format!("api {path} --host https://git.cafe/api --no-input --no-update-check");
        self.answers(&args, code, "", body)
    }

    fn repo(&self) -> RepoId {
        RepoId::from_url(&format!("https://{}/team/project", self.host)).unwrap()
    }

    async fn read(&self, plan: FetchPlan) -> Batch {
        self.forge.read(self.host, &plan).await.unwrap()
    }

    async fn branch(&self, name: &str) -> Result<Found, ReadError> {
        let branch = BranchId {
            repo: self.repo(),
            head: Head::Branch(name.to_owned()),
        };
        let mut read = self
            .read(FetchPlan {
                branches: vec![branch],
                ..FetchPlan::default()
            })
            .await;
        match read.failed_branches.pop() {
            Some((_, error)) => Err(error),
            None => Ok(read.branches.remove(0).1),
        }
    }

    async fn detail(&self, number: u32) -> Result<PrDetail, ReadError> {
        let pr = PrId {
            repo: self.repo(),
            number,
        };
        let mut read = self
            .read(FetchPlan {
                details: vec![pr],
                ..FetchPlan::default()
            })
            .await;
        match read.failed_prs.pop() {
            Some((_, error)) => Err(error),
            None => Ok(read.details.remove(0).1.unwrap()),
        }
    }

    /// The account `rho/forge/list` shows, or why there is none.
    async fn account(&self) -> Result<String, CallFailed> {
        let (environment, origin) = self.login.environment_and_origin().await;
        let listing = ForgeListing {
            environment: &environment,
            origin,
            deadline: tokio::time::Instant::now() + CALL_DEADLINE,
        };
        let status = self.forge.look(&listing).await.status?.unwrap();
        Ok(status.accounts[0].login.clone())
    }
}

const OK: &str = "HTTP/2.0 200 OK";

fn candidate(number: u32, repo_id: u64) -> Json {
    json!({
        "number": number, "title": "Fix", "state": "open", "merged": false,
        "html_url": format!("https://codeberg.org/team/project/pulls/{number}"),
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        "head": {"ref": "a/b&c", "repo_id": repo_id, "sha": "a".repeat(40)},
        "base": {"ref": "main", "repo_id": 1}
    })
}

fn page(state: &str, page: u32) -> String {
    format!("/repos/team/project/pulls?state={state}&head=a%2Fb%26c&limit=50&page={page}")
}

// Covers: a program lacks the input or variable its file names, gets one it
// doesn't name, or hands a value to the script, whose words people and logs
// see. And a variable that isn't set must be named, not skipped.
// Owner: host scripts' programs
#[tokio::test]
async fn a_program_gets_the_named_variables_and_the_script_never_their_values() {
    const SOURCE: &str = r#"
extension(name = "Demo", version = "1", api = "experimental-1", runs = ["demo"],
    env = ["DEMO_TOKEN", "DEMO_LONGER", "DEMO_MODE"], git_hosts = {"git.example": {"name": "Demo"}})
def branch(ask): return None
def summary(ask):
    ran = run(["demo"], stdin = ask["text"])
    failed(ran.out + "|" + ran.err)
"#;
    let home = tempfile::tempdir().unwrap();
    rho_tui_pty::write_program(
        &home.path().join("demo"),
        "#!/bin/sh\n[ \"$DEMO_TOKEN\" = s3cret-value ] || exit 1\n\
         printf '%s' \"$(cat) $DEMO_TOKEN $DEMO_MODE ${DEMO_OTHER-unset}\"\n\
         printf '%s' \"bad $DEMO_LONGER\" >&2\n",
    );
    let path = home.path().to_str().unwrap();
    let ask = async |more: &[(&str, &str)]| {
        let given = [
            ("HOME", path),
            ("PATH", &format!("{path}:/usr/bin:/bin")),
            ("DEMO_TOKEN", "s3cret-value"),
            ("DEMO_MODE", "fast"),
            ("DEMO_OTHER", "unnamed"),
        ];
        let environment = given
            .iter()
            .chain(more)
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
        let login = Arc::new(UserLogin::given(environment.collect()));
        let script = HostScript::read("demo", SOURCE).unwrap().remove(0);
        let source = crate::script::call::Source::script(script, login);
        let ready = source.ready().await?;
        ready
            .answer(Verb::Summary, &json!({"text": "a comment"}))
            .await
    };
    let said = ask(&[("DEMO_LONGER", "s3cret-value-2")]).await.unwrap_err();
    assert_eq!(
        (said.kind, said.message.as_str()),
        (
            FailedAs::Failed,
            "a comment [secret DEMO_TOKEN] fast unset|bad [secret DEMO_LONGER]"
        )
    );
    let missing = ask(&[]).await.unwrap_err();
    assert_eq!(missing.kind, FailedAs::NoVariable);
    assert!(missing.message.contains("DEMO_LONGER"), "{missing}");
}

// Covers: the selected login reaches tea even when another account is the
// default, without the login environment's token or host, and a login list
// that fails can be tried again.
// Owner: the Gitea script
#[tokio::test]
async fn tea_uses_only_the_saved_login_and_keeps_process_failures_retryable() {
    let logins = json!([
        {"name": "other", "url": "https://gitea.com", "default": "true"},
        {"name": "work", "url": "https://codeberg.org"}
    ]);
    let fixture =
        Fixture::new("codeberg.org")
            .logins(logins)
            .api("/user", OK, &json!({"login": "alice"}));
    assert_eq!(fixture.account().await.unwrap(), "alice");

    let broken = fixture.answers(LOGINS, 1, "private-diagnostic", &json!(null));
    let error = broken.detail(1).await.unwrap_err();
    assert_eq!(error.definite(), None);
    assert!(!error.to_string().contains("private-diagnostic"));
}

#[tokio::test]
async fn tea_uses_the_exact_server_not_the_login_name_or_default() {
    let login = |name: &str, url: &str| json!({"name": name, "url": url});
    let codeberg = || login("work", "https://codeberg.org/");
    let account = async |logins| {
        let fixture = Fixture::new("codeberg.org").logins(json!(logins)).api(
            "/user",
            OK,
            &json!({"login": "alice"}),
        );
        fixture.account().await.map_err(|error| error.kind)
    };
    let other = login("codeberg.org", "https://gitea.com");
    assert_eq!(account(vec![other, codeberg()]).await.unwrap(), "alice");
    for (logins, expected) in [
        (
            vec![login("work", "https://codeberg.org.example")],
            FailedAs::SignedOut,
        ),
        (
            vec![login("work", "http://codeberg.org")],
            FailedAs::SignedOut,
        ),
        (
            vec![codeberg(), login("WORK", "https://gitea.com")],
            FailedAs::Failed,
        ),
        (
            vec![codeberg(), login("other", "https://codeberg.org")],
            FailedAs::Failed,
        ),
    ] {
        assert_eq!(account(logins).await, Err(expected));
    }
}

#[tokio::test]
async fn a_successful_tea_process_can_still_report_an_http_error() {
    for (status, expected) in [
        ("HTTP/2.0 401 Unauthorized", FailedAs::SignedOut),
        ("HTTP/2.0 404 Not Found", FailedAs::NotFound),
        ("HTTP/2.0 502 Bad Gateway", FailedAs::Failed),
        ("unexpected output", FailedAs::Failed),
    ] {
        let fixture = Fixture::codeberg().api("/user", status, &json!({"message": "no"}));
        assert_eq!(fixture.account().await.unwrap_err().kind, expected);
    }
}

#[tokio::test]
async fn a_fork_and_an_unrelated_head_cannot_hide_the_newest_local_pull() {
    let mut other = candidate(/*number*/ 4, /*repo_id*/ 1);
    other["head"]["ref"] = "another".into();
    let second = candidate(/*number*/ 3, /*repo_id*/ 2);
    let third = candidate(/*number*/ 2, /*repo_id*/ 1);
    let fourth = candidate(/*number*/ 1, /*repo_id*/ 1);
    let pulls = json!([other, second, third, fourth]);
    let fixture = Fixture::codeberg().api(&page("open", 1), OK, &pulls);
    let Found::Pr(pr) = fixture.branch("a/b&c").await.unwrap() else {
        panic!("missing local pull")
    };
    assert_eq!(pr.id.number, 2);
}

// Covers: two full pages of pull requests of a real size are read and
// decoded, and what may be missing past them is never "none".
// Owner: the Gitea script
#[tokio::test]
async fn an_incomplete_open_search_cannot_fall_back_to_closed_or_missing() {
    let full: Vec<Json> = (1..=50)
        .map(|number| {
            let mut pull = candidate(number, /*repo_id*/ 2);
            // A page of 50 on codeberg.org was 1.77 MB on 2027-01-01.
            pull["body"] = "x".repeat(36_000).into();
            pull
        })
        .collect();
    let fixture = Fixture::codeberg()
        .api(&page("open", 1), OK, &json!(full))
        .api(&page("open", 2), OK, &json!(full))
        .api(&page("closed", 1), OK, &json!([]));
    let error = fixture.branch("a/b&c").await.unwrap_err();
    assert!(error.to_string().contains("100 newest open"), "{error}");
}

// Covers: a clone that doesn't know its default branch asks for it, which on
// a busy repository ends in an error instead of no pull request.
// Owner: the Gitea script
#[tokio::test]
async fn the_default_branch_has_no_pull_request() {
    let mut other = candidate(/*number*/ 1, /*repo_id*/ 2);
    other["base"]["repo"] = json!({"default_branch": "a/b&c"});
    let fixture = Fixture::codeberg().api(&page("open", 1), OK, &json!(vec![other; 50]));
    assert_eq!(fixture.branch("a/b&c").await.unwrap(), Found::None);
}

/// The forges of the built-in scripts, run with what `login` gives.
fn forges(login: &Arc<UserLogin>) -> ForgeRegistry {
    ForgeRegistry::for_daemon(Arc::clone(login))
        .with_scripts(Box::new(|| Box::pin(std::future::ready(built_in()))))
}

// Covers: a linked pull request nobody touched for a day is read again after
// the usual time, as before these hosts had scripts, not once an hour as
// through an adapter program.
// Owner: PR service
#[tokio::test]
async fn a_quiet_pull_request_keeps_its_pace() {
    let now = 1_800_000_000_000;
    let fixture = Fixture::codeberg().api(
        "/repos/team/project/pulls/1",
        OK,
        &candidate(/*number*/ 1, /*repo_id*/ 1),
    );
    let service = PullRequests::open(&fixture.home.path().join("state"), forges(&fixture.login));
    let inbox = service.inbox(&SessionId::new(), fixture.home.path());
    let url = "https://codeberg.org/team/project/pulls/1";
    inbox.link(url, LinkOrigin::Agent, now).await.unwrap();
    let reads = || {
        let asked = std::fs::read_to_string(fixture.home.path().join("asked")).unwrap();
        asked.lines().filter(|line| line.ends_with("/1")).count()
    };
    service.tick(now).await;
    assert_eq!(reads(), 1);
    let next = now + u64::try_from(LINKED_POLL.as_millis()).unwrap();
    service.tick(next).await;
    assert_eq!(reads(), 2);
}

// Covers: listing the hosts runs the login shell again for each program most
// people don't have.
// Owner: forge list
#[tokio::test]
async fn a_missing_program_does_not_ask_the_login_shell_again() {
    let home = tempfile::tempdir().unwrap();
    let shell = home.path().join("shell");
    rho_tui_pty::write_program(&shell, "#!/bin/sh\necho >> asked\nexec /bin/sh \"$@\"\n");
    let login = Arc::new(UserLogin::new(
        Some(Login {
            home: home.path().to_owned(),
            shell,
            path: "/nowhere:/usr/bin:/bin".to_owned(),
        }),
        /*excluded*/ &[],
    ));
    let (environment, origin) = login.environment_and_origin().await;
    let listing = ForgeListing {
        environment: &environment,
        origin,
        deadline: tokio::time::Instant::now() + CALL_DEADLINE,
    };
    for served in forges(&login).trusted().await {
        if BUILT_IN
            .iter()
            .any(|(_, source)| source.contains(&served.host))
        {
            let listed = served
                .forge
                .list(&listing, &served.host, served.source)
                .await;
            assert_eq!(listed.state, ForgeState::Missing, "{}", served.host);
        }
    }
    let asked = std::fs::read_to_string(home.path().join("asked")).unwrap();
    assert_eq!(asked.lines().count(), 1);
}

#[tokio::test]
async fn merged_is_distinct_from_closed_even_when_the_head_repository_is_gone() {
    let pull = json!({
        "number": 1, "title": "Fix", "state": "closed", "merged": true,
        "html_url": "https://codeberg.org/team/project/pulls/1",
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-02T00:00:00Z",
        "head": {"ref": "topic", "repo": null, "sha": ""}, "base": {"ref": "main"},
        "merge_commit_sha": "d".repeat(40), "user": {"login": "sam"}, "body": "details"
    });
    let fixture = Fixture::codeberg().api("/repos/team/project/pulls/1", OK, &pull);
    let pr = fixture.detail(1).await.unwrap();
    assert_eq!(pr.summary.state, PrState::Merged);
    assert_eq!(pr.merge_commit, Some("d".repeat(40)));
    assert_eq!(pr.author, "sam");
    assert_eq!(pr.body, "details");
}

// Covers: a draft flag on a closed PR must not make it look active again.
// Owner: the GitCafe script
#[tokio::test]
async fn only_open_pulls_can_be_drafts() {
    for (state, expected) in [
        ("open", PrState::Draft),
        ("closed", PrState::Closed),
        ("merged", PrState::Merged),
    ] {
        let pull = json!({
            "number": 42, "title": "Fix", "state": state, "draft": true,
            "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-25T00:00:00Z",
            "sourceBranch": "fix/login", "targetBranch": "main", "changedFiles": null
        });
        let fixture = Fixture::new("git.cafe").cafe("/repos/team/project/pulls/42", 0, &pull);
        let detail = fixture.detail(42).await.unwrap();
        assert_eq!(detail.summary.state, expected);
        assert_eq!(detail.summary.url, "https://git.cafe/team/project/pull/42");
        assert_eq!(detail.summary.change.rollup, Rollup::Unsaid);
        assert_eq!(detail.changed_files, None);
    }
}

// Covers: an open pull request wins, one that isn't of the branch is refused,
// and cafe's exit codes say what went wrong.
// Owner: the GitCafe script
#[tokio::test]
async fn gitcafe_finds_a_branch_and_reads_its_exit_codes() {
    let list = "/repos/team/project/pulls?sourceBranches=%5B%22fix%2Flogin%22%5D&crossForkValues=%5Bfalse%5D&sort=newest&limit=1";
    let open = format!("{list}&state=open");
    let pull = |branch: &str| {
        json!({"items": [{
            "number": 7, "title": "Fix", "state": "closed", "draft": false,
            "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-25T00:00:00Z",
            "sourceBranch": branch, "targetBranch": "main"
        }]})
    };
    let none = json!({"items": []});
    let found = Fixture::new("git.cafe")
        .cafe(&open, 0, &none)
        .cafe(list, 0, &pull("fix/login"));
    let Found::Pr(pr) = found.branch("fix/login").await.unwrap() else {
        panic!("missing pull request")
    };
    assert_eq!(pr.id.number, 7);
    let other = Fixture::new("git.cafe").cafe(&open, 0, &pull("another"));
    assert!(other.branch("fix/login").await.is_err());
    for (code, expected) in [
        (3, FailedAs::SignedOut),
        (5, FailedAs::NotFound),
        (1, FailedAs::Failed),
    ] {
        let fixture = Fixture::new("git.cafe").cafe("/auth/principal", code, &json!({}));
        assert_eq!(fixture.account().await.unwrap_err().kind, expected);
    }
}

#[test]
fn shorthand_and_links_stay_on_the_saved_login_host() {
    for host in ["gitea.com", "codeberg.org"] {
        let forge = Fixture::new(host).forge;
        let repo = RepoId::from_url(&format!("git@{host}:team/app.git")).unwrap();
        let url = format!("https://{host}/other/lib/pulls/7");
        let linked = forge
            .reference(&format!("{url}/files?tab=1"), None)
            .unwrap();
        assert_eq!(linked.url, url);
        assert_eq!(forge.reference("other/lib#7", Some(&repo)).unwrap(), linked);
    }
}

// Covers: a file that can't serve the hosts it names is refused before it
// answers for them.
// Owner: git host scripts
#[test]
fn a_file_says_why_it_cannot_connect_a_host() {
    let file = |fields: &str, rest: &str| {
        format!("extension(runs = [\"tea\"], {fields})\ndef summary(a): return None\n{rest}")
    };
    let branch = "def branch(a): return None";
    for (source, expected) in [
        (
            file("git_hosts = {\"github.com\": {\"name\": \"x\"}}", branch),
            "github.com",
        ),
        (
            file("git_hosts = {\"a.example\": {\"name\": \"x\"}}", ""),
            "branch()",
        ),
        (
            file(
                "git_hosts = {\"a.example\": {\"name\": \"x\", \"actions\": [\"comment\"]}}",
                branch,
            ),
            "act()",
        ),
        (file("git_hosts = {\"a.example\": {}}", branch), "name"),
        (
            file("git_hosts = {name: {} for name in []}", branch),
            "without running",
        ),
    ] {
        let Err(error) = HostScript::read("x.star", &source) else {
            panic!("accepted {source}")
        };
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }
}
