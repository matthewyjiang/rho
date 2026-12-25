use std::{
    collections::{BTreeMap, HashMap},
    fs::OpenOptions,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    sync::{Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    forge_adapter::{read_description, read_detail, read_summary},
    methods::{ForgePullRequestAction, PullRequestActionKind, PullRequestMergeMethod},
    ClientEnvironment, PullRequestDetail, PullRequestMergeable, PullRequestRepoHead,
    PullRequestReview, PullRequestRollup, PullRequestSummary, PullRequestTrouble,
};
use rho_sdk::SessionId;
use serde_json::{json, Value};
use tempfile::TempDir;

use super::{
    answer::{detail, detail_of, summary, About, Offers},
    custom::offered,
    links::Links,
    run::{AdapterFailed, FailedAs, ANSWER_MAX_BYTES, CALL_DEADLINE},
    *,
};
use crate::{
    app::pull_requests::{
        checkout::{Checkout, Worktree},
        forge::Forge as _,
        gh::ReadError,
        inbox::PullRequestError,
        model::{BranchId, CheckStatus, FetchPlan, Found, Head, PrId, PrState, RepoId},
        record::LinkOrigin,
        registry::ForgeRegistry,
        service::{Detailed, PullRequests, Snapshot},
        target,
    },
    config::{AdapterConfig, ForgeConfig, ForgesConfig},
    daemon::user_login::{Login, UserLogin},
    executable::write_program,
    git::test_git::git,
    process_tree::process_is_running,
};

const HOST: &str = "git.example.com";
const HEAD: &str = "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c";
const PUSHED: &str = "0123456789abcdef0123456789abcdef01234567";
/// In unix milliseconds.
const NOW: u64 = 1_800_000_000_000;

/// An adapter written in `sh`: what it does with the request in `$request`,
/// by `$verb`. `describe` answers `offers`, and calls `$dir` its folder.
struct Fake {
    dir: TempDir,
}

impl Fake {
    fn new(offers: &str, body: &str) -> Self {
        let fake = Self {
            dir: TempDir::new().unwrap(),
        };
        fake.write("adapter", offers, body);
        fake
    }

    fn write(&self, name: &str, offers: &str, body: &str) {
        let dir = self.dir.path().display();
        let script = format!(
            "#!/bin/sh\ndir='{dir}'\nrequest=$(cat)\nfor verb; do :; done\nif [ $verb = describe ]; then echo '{{\"protocol\":1,\"name\":\"Fake\"{offers}}}'; exit; fi\n{body}\n"
        );
        write_program(&self.dir.path().join(name), &script);
    }

    fn login(&self) -> Arc<UserLogin> {
        let home = self.dir.path().to_str().unwrap();
        let variables = [("HOME", home), ("PATH", "/usr/bin:/bin"), ("SECRET", "s3")];
        let environment: ClientEnvironment = variables
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        Arc::new(UserLogin::given(environment))
    }

    /// Served as an entry whose `command` is `~/adapter` would be.
    fn forge(&self) -> ExternalForge {
        self.forge_of(json!({ "command": ["~/adapter"] }))
    }

    fn forge_of(&self, entry: Value) -> ExternalForge {
        let ForgeConfig::Adapter(config) = serde_json::from_value(entry).unwrap() else {
            panic!("not an adapter's entry");
        };
        ExternalForge::new(HOST.to_owned(), config, self.login())
    }

    /// What it wrote in its file `name`.
    fn wrote(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap()
    }
}

fn repo() -> RepoId {
    RepoId {
        host: HOST.to_owned(),
        owner: "group/sub".to_owned(),
        name: "app".to_owned(),
    }
}

fn pr(number: u32) -> PrId {
    PrId {
        repo: repo(),
        number,
    }
}

/// A summary of pull request `number` with `more` fields over the required
/// ones.
fn answer(number: u32, more: Value) -> Value {
    let mut answer = json!({
        "repo": { "owner": "group/sub", "name": "app" },
        "number": number,
        "title": "Fix login",
        "url": format!("https://{HOST}/group/sub/app/pulls/{number}"),
        "state": "open",
    });
    let fields = answer.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    answer
}

fn offers(detail: bool, actions: &[PullRequestActionKind]) -> Offers {
    Offers {
        name: "Fake".to_owned(),
        detail,
        diff: false,
        status: false,
        by_commit: false,
        actions: actions.to_vec(),
        custom: Vec::new(),
        groups: Vec::new(),
        links: Default::default(),
    }
}

// Covers: a read asks for each branch, summary and detail on its own, a
// nested owner included, and each failure is that one's alone, by its kind:
// the errors the format has, one a later rho knows, stdout that isn't JSON
// with the last line of stderr, an answer about another pull request, and
// one with a wrong field, which it names.
// Owner: forge adapters
#[tokio::test]
async fn a_read_asks_for_each_thing_and_keeps_each_failure_apart() {
    let summary_of = |number| answer(number, json!({}));
    let fake = Fake::new(
        r#","verbs":["detail"]"#,
        &format!(
            r#"case "$verb $request" in
branch*'"owner":"group/sub"'*fix/login*) echo '{branch}' ;;
branch*) echo null ;;
*'"number":1}}') echo '{ok}' ;;
*'"number":2}}') echo '{{"error":{{"kind":"not_found","message":"No such pull request."}}}}'; exit 1 ;;
*'"number":3}}') echo '{{"error":{{"kind":"signed_out","message":"Set TOKEN."}}}}'; exit 1 ;;
*'"number":4}}') echo '{{"error":{{"kind":"rate_limited","message":"Slow down."}}}}' ;;
*'"number":5}}') echo oops; printf 'Traceback\nValueError: no\n\n' >&2; exit 1 ;;
*'"number":6}}') echo '{ok}' ;;
*'"number":7}}') echo '{opened}' ;;
*'"number":8}}') exit 3 ;;
detail*'"number":9}}') echo '{detail}' ;;
esac"#,
            branch = summary_of(1),
            ok = summary_of(1),
            opened = answer(7, json!({ "state": "opened" })),
            detail = answer(9, json!({ "author": "ana" })),
        ),
    );
    let branch = |name: &str| BranchId {
        repo: repo(),
        head: Head::Branch(name.to_owned()),
    };
    let plan = FetchPlan {
        branches: vec![branch("fix/login"), branch("none")],
        links: (1..=8).map(pr).collect(),
        details: vec![pr(9)],
    };

    let batch = fake.forge().read(HOST, &plan).await.unwrap();

    let branches: HashMap<String, Option<PrId>> = batch
        .branches
        .into_iter()
        .map(|(branch, found)| match found {
            Found::Pr(summary) => (branch.head.to_string(), Some(summary.id)),
            Found::None | Found::OnlyForks(_) => (branch.head.to_string(), None),
        })
        .collect();
    let expected = [("fix/login", Some(pr(1))), ("none", None)];
    assert_eq!(
        branches,
        expected
            .map(|(name, found)| (name.to_owned(), found))
            .into()
    );
    let linked: Vec<PrId> = batch.links.into_iter().map(|(pr, _)| pr).collect();
    assert_eq!(linked, [pr(1)]);
    let authors: Vec<_> = batch
        .details
        .into_iter()
        .map(|(pr, detail)| (pr, detail.unwrap().author))
        .collect();
    assert_eq!(authors, [(pr(9), "ana".to_owned())]);
    assert_eq!(batch.failed_branches, []);
    let mut failed: Vec<(u32, FailedAs, String)> = batch
        .failed_prs
        .into_iter()
        .map(|(pr, error)| match error {
            ReadError::Adapter(AdapterFailed { kind, message }) => (pr.number, kind, message),
            error => panic!("{error:?}"),
        })
        .collect();
    failed.sort_by_key(|(number, ..)| *number);
    let wrong_field = failed.remove(5);
    assert_eq!((wrong_field.0, wrong_field.1), (7, FailedAs::BadAnswer));
    assert!(wrong_field.2.contains("`state`"), "{}", wrong_field.2);
    let expected = [
        (2, FailedAs::NotFound, "No such pull request."),
        (3, FailedAs::SignedOut, "Set TOKEN."),
        (4, FailedAs::Failed, "Slow down."),
        (5, FailedAs::Failed, "ValueError: no"),
        (
            6,
            FailedAs::BadAnswer,
            "The adapter's summary answer is wrong: it is about group/sub/app#1, and rho asked for group/sub/app#6",
        ),
        (
            8,
            FailedAs::Failed,
            "The adapter's summary exited with status 3 and didn't say why.",
        ),
    ];
    assert_eq!(
        failed,
        expected.map(|(number, kind, message)| (number, kind, message.to_owned()))
    );
}

// Covers: calls that hang are ended at the deadline with everything they
// started, and once all that run have hung, the rest of the read fails
// without a call.
// Owner: forge adapters
#[tokio::test]
async fn hung_calls_are_killed_and_end_the_read() {
    // Each starts a child, names it on the pipe, and waits for it.
    let fake = Fake::new("", "sleep 1000 & echo $! > \"$dir/pids\"\nwait");
    let pipe = fake.dir.path().join("pids");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    // Open to write too, so it never reads as ended between two writers.
    let pids = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe)
        .unwrap();
    let forge = fake.forge();
    let plan = FetchPlan {
        links: (1..=10).map(pr).collect(),
        ..FetchPlan::default()
    };

    let started = tokio::task::spawn_blocking(move || {
        let lines = BufReader::new(pids).lines().take(external::CALLS_AT_ONCE);
        lines
            .map(|pid| pid.unwrap().parse().unwrap())
            .collect::<Vec<i32>>()
    });
    let hung = async {
        let pids = started.await.unwrap();
        tokio::time::pause();
        tokio::time::advance(CALL_DEADLINE).await;
        tokio::time::resume();
        pids
    };
    let (batch, pids) = tokio::join!(forge.read(HOST, &plan), hung);

    let failed = batch.unwrap().failed_prs;
    let late = failed.iter().filter(|(_, error)| {
        matches!(error, ReadError::Adapter(failed) if failed.kind == FailedAs::TimedOut)
    });
    assert_eq!((late.count(), failed.len()), (10, 10));
    // Killed already; the kernel may take a moment to say so.
    while pids.iter().any(|pid| process_is_running(*pid)) {
        tokio::task::yield_now().await;
    }
}

// Covers: only a slow failure that the forge didn't give says it may be out
// of reach.
// Owner: forge adapters
#[test]
fn only_slow_failures_without_an_answer_put_the_forge_in_doubt() {
    use FailedAs::{BadAnswer, Failed, NotFound, SignedOut, TimedOut};
    let slow = external::SLOW_FAILURE;
    let quick = slow - Duration::from_millis(1);
    let cases = [
        (Some(Failed), slow, true),
        (Some(TimedOut), CALL_DEADLINE, true),
        (Some(Failed), quick, false),
        (Some(NotFound), slow, false),
        (Some(SignedOut), slow, false),
        (Some(BadAnswer), slow, false),
        (None, slow, false),
    ];
    for (failed, took, expected) in cases {
        let doubt = external::may_be_out_of_reach(failed, took);
        assert_eq!(doubt, expected, "{failed:?} after {took:?}");
    }
}

// Covers: once every running call has failed slowly, as one does whose
// adapter gives up on a forge that is down, the rest of the read fails
// without a call. An answer from one of them, or from another repository,
// which is asked before that, lets the read go on, and with the other
// repository first.
// Owner: forge adapters
#[tokio::test]
async fn slow_failures_end_the_read_only_when_nothing_else_answers() {
    let other = |number| PrId {
        repo: RepoId {
            name: "other".to_owned(),
            ..repo()
        },
        number,
    };
    // Whether pull request 1 answers, those of another repository after the
    // 10 of this one, and how many then answer, fail, and are never asked for.
    let cases = [
        (false, vec![], (0, 8, 2)),
        (true, vec![], (3, 7, 0)),
        (false, (11..=27).map(other).collect(), (19, 8, 0)),
    ];
    for (first_answers, others, expected) in cases {
        // The first 8 say they started, then wait to be let go. Where there
        // are others, 9 and 10 answer only once 9 of 12 to 27 have, as is
        // sure when those 16 go first, 8 at once.
        let fake = Fake::new(
            "",
            &format!(
                r#"n=${{request##*:}}; n=${{n%%\}}*}}
says() {{ echo '{answer}' | sed "s/1000/$n/g; s/\"app\"/\"$1\"/"; exit; }}
fails() {{ echo '{{"error":{{"kind":"failed","message":"No answer."}}}}'; exit 1; }}
case $n in
9|10) if {alone} || [ $(wc -l < "$dir/others") -ge 9 ]; then says app; else fails; fi ;;
11) says other ;;
1?|2?) echo >> "$dir/others"; says other ;;
esac
echo > "$dir/started"
read -r go < "$dir/go"
if {first_answers} && [ $n = 1 ]; then says app; else fails; fi"#,
                answer = answer(1000, json!({})),
                alone = others.is_empty(),
            ),
        );
        let pipe = |name: &str| {
            let path = fake.dir.path().join(name);
            let made = std::process::Command::new("mkfifo").arg(&path).status();
            assert!(made.unwrap().success());
            // Open to write too, so it never reads as ended between two writers.
            let mut both = OpenOptions::new();
            both.read(true).write(true).open(path).unwrap()
        };
        let (mut started, mut go) = (pipe("started"), pipe("go"));
        let forge = fake.forge();
        let plan = FetchPlan {
            links: (1..=10).map(pr).chain(others.clone()).collect(),
            ..FetchPlan::default()
        };

        let all_started = tokio::task::spawn_blocking(move || {
            started.read_exact(&mut [0; external::CALLS_AT_ONCE])
        });
        let let_go = async {
            all_started.await.unwrap().unwrap();
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(30)).await;
            tokio::time::resume();
            go.write_all(&[b'\n'; external::CALLS_AT_ONCE]).unwrap();
        };
        let (batch, ()) = tokio::join!(forge.read(HOST, &plan), let_go);

        let batch = batch.unwrap();
        let failed_as = |kind| {
            let failed = batch.failed_prs.iter();
            failed
                .filter(
                    |(_, error)| matches!(error, ReadError::Adapter(failed) if failed.kind == kind),
                )
                .count()
        };
        let ended = (
            batch.links.len(),
            failed_as(FailedAs::Failed),
            failed_as(FailedAs::TimedOut),
        );
        assert_eq!(ended, expected, "{first_answers}, {others:?}");
        assert_eq!(batch.out_of_reach.is_some(), expected.0 == 0);
    }
}

// Covers: the poll reads as many of an adapter's pull requests in a batch as
// it runs at once, so who waits gets in after one call's time, and takes the
// repositories in turn.
// Owner: forge adapters
#[test]
fn a_poll_goes_in_batches_of_the_calls_that_run_at_once() {
    let of = |name: &str, number| PrId {
        repo: RepoId {
            name: name.to_owned(),
            ..repo()
        },
        number,
    };
    let plan = FetchPlan {
        links: (1..=9).map(|number| of("a", number)).collect(),
        details: (10..=11).map(|number| of("b", number)).collect(),
        ..FetchPlan::default()
    };

    let batches = Fake::new("", "").forge().batches(plan);

    let numbers = |prs: &[PrId]| prs.iter().map(|pr| pr.number).collect::<Vec<_>>();
    let batches: Vec<_> = batches
        .iter()
        .map(|plan| (numbers(&plan.links), numbers(&plan.details)))
        .collect();
    let expected = [
        (vec![1, 2, 3, 4, 5, 6], vec![10, 11]),
        (vec![7, 8, 9], vec![]),
    ];
    assert_eq!(batches, expected);
}

// Covers: two sessions' lookups that share one call each go by their own
// checkout, one kept with a commit its adapter doesn't go by, and both hear
// what the call said: also when it got no answer, on which neither may be
// marked done.
// Owner: PR poller
#[tokio::test]
async fn lookups_that_share_a_call_share_what_it_said() {
    let found = format!("echo '{}'", answer(7, json!({})));
    let failed = r#"echo '{"error":{"kind":"failed","message":"No."}}'; exit 1"#;
    for (says, answered) in [(found.as_str(), true), (failed, false)] {
        let fake = Fake::new("", &format!("echo $verb >> \"$dir/calls\"\n{says}"));
        let service = PullRequests::open(&fake.dir.path().join("state"), served_by(&fake));
        let look_up = |head: Head| {
            let checkout = Checkout::Branch {
                branch: BranchId { repo: repo(), head },
                worktree: Worktree::Own { added_at: 0 },
                builds_on: Vec::new(),
            };
            let inbox = service.inbox(&SessionId::new(), fake.dir.path());
            async move {
                let answered = inbox.look_up_own_branches(checkout, NOW).await;
                (answered, inbox.list(NOW).len())
            }
        };

        let by_name = look_up(Head::Branch("fix".to_owned()));
        let by_commit = look_up(Head::Commit {
            oid: HEAD.to_owned(),
            branch: Some("fix".to_owned()),
        });
        let both = tokio::join!(by_name, by_commit);

        let each = (answered, usize::from(answered));
        assert_eq!(both, (each, each), "{says}");
        let calls = fake.wrote("calls");
        assert_eq!(calls.lines().filter(|verb| *verb == "branch").count(), 1);
    }
}

// Covers: an adapter whose `describe` gives `lookup` `commit` is asked
// `branch` with the whole head too, and without `branch` on none, and finds
// what it answers; one that doesn't is asked by name alone, as before, and
// a lookup with no branch finds none without asking. Otherwise a commit
// would reach an adapter that can't read one, as a `branch` with no name.
// Owner: forge adapters
#[tokio::test]
async fn a_lookup_by_commit_goes_only_to_an_adapter_that_goes_by_commit() {
    let by_commit = |branch: Option<&str>| BranchId {
        repo: repo(),
        head: Head::Commit {
            oid: HEAD.to_owned(),
            branch: branch.map(str::to_owned),
        },
    };
    let by_name = BranchId {
        repo: repo(),
        head: Head::Branch("fix".to_owned()),
    };
    let plan = FetchPlan {
        branches: vec![by_commit(None), by_commit(Some("main")), by_name.clone()],
        ..FetchPlan::default()
    };
    let body = format!(
        r#"printf '%s %s\n' "$verb" "$request" >> "$dir/asked"
case "$request" in
*'"branch":"main"'*) echo '{found}' ;;
*) echo null ;;
esac"#,
        found = answer(4, json!({}))
    );
    let request = |branch: Option<&str>, head_oid: bool| {
        let mut request = json!({
            "host": HOST,
            "repo": { "owner": "group/sub", "name": "app" },
        });
        if let Some(branch) = branch {
            request["branch"] = json!(branch);
        }
        if head_oid {
            request["head_oid"] = json!(HEAD);
        }
        request
    };

    for (described, found, asked) in [
        (
            r#","lookup":"commit""#,
            vec![
                (by_commit(None), None),
                (by_name.clone(), None),
                (by_commit(Some("main")), Some(pr(4))),
            ],
            vec![
                request(None, true),
                request(Some("fix"), false),
                request(Some("main"), true),
            ],
        ),
        (
            "",
            vec![
                (by_commit(None), None),
                (by_name.clone(), None),
                (by_commit(Some("main")), None),
            ],
            vec![request(Some("fix"), false)],
        ),
    ] {
        let fake = Fake::new(described, &body);
        let batch = fake.forge().read(HOST, &plan).await.unwrap();

        let mut answered: Vec<(BranchId, Option<PrId>)> = batch
            .branches
            .into_iter()
            .map(|(branch, found)| match found {
                Found::Pr(summary) => (branch, Some(summary.id)),
                Found::None | Found::OnlyForks(_) => (branch, None),
            })
            .collect();
        answered.sort_by_key(|(branch, _)| branch.head.branch().map(str::to_owned));
        assert_eq!(answered, found, "{described}");
        let ran = std::fs::read_to_string(fake.dir.path().join("asked")).unwrap_or_default();
        let mut ran: Vec<Value> = ran
            .lines()
            .map(|line| {
                let (verb, request) = line.split_once(' ').unwrap();
                assert_eq!(verb, "branch");
                serde_json::from_str(request).unwrap()
            })
            .collect();
        ran.sort_by_key(|request| request.get("branch").map(Value::to_string));
        assert_eq!(ran, asked, "{described}");
    }
}

// Covers: an adapter runs in the home with only the base variables and those
// its entry names, under the names it gives them, its arguments before the
// verb and never through a shell; an entry whose program or variable is
// missing says which, but not for certain when the login shell failed; and
// an answer over the limit names it.
// Owner: forge adapters
#[tokio::test]
async fn an_adapter_gets_what_its_entry_names_and_nothing_else() {
    let fake = Fake::new(
        "",
        r#"[ "$1" = flood ] && exec head -c 9000000 /dev/zero
printf '%s|' "$TOKEN" "${SECRET-unset}" "$PWD" "$@" > "$dir/ran"; echo null"#,
    );
    let plan = FetchPlan {
        branches: vec![BranchId {
            repo: repo(),
            head: Head::Branch("main".to_owned()),
        }],
        ..FetchPlan::default()
    };
    let command = |arg: &str, source: &str| json!({ "command": ["~/adapter", arg], "env_from_env": { "TOKEN": source } });

    let forge = fake.forge_of(command("$(id) *", "SECRET"));
    let batch = forge.read(HOST, &plan).await.unwrap();
    assert_eq!(batch.failed_branches, []);
    let home = std::fs::canonicalize(fake.dir.path()).unwrap();
    assert_eq!(
        fake.wrote("ran"),
        format!("s3|unset|{}|$(id) *|branch|", home.display())
    );

    for (entry, kind, names) in [
        (command("", "ABSENT"), FailedAs::NoVariable, "ABSENT"),
        (
            json!({ "command": ["no-such-adapter"] }),
            FailedAs::NoProgram,
            "no-such-adapter",
        ),
    ] {
        match fake.forge_of(entry).read(HOST, &plan).await {
            Err(ReadError::Adapter(failed)) => {
                assert_eq!(failed.kind, kind);
                assert!(failed.message.contains(names), "{}", failed.message);
            }
            read => panic!("{read:?}"),
        }
    }

    // A login shell that fails says nothing about a program it would find,
    // and one named by its path is still missing.
    write_program(&fake.dir.path().join("shell"), "#!/bin/sh\nexit 1\n");
    let login = Login {
        home: fake.dir.path().to_owned(),
        shell: fake.dir.path().join("shell"),
        path: "/usr/bin:/bin".to_owned(),
    };
    let login = Arc::new(UserLogin::new(Some(login)));
    for (program, kind) in [
        ("no-such-adapter", FailedAs::NotStarted),
        ("~/no-such-adapter", FailedAs::NoProgram),
    ] {
        let config = AdapterConfig::new(vec![program.to_owned()], BTreeMap::new()).unwrap();
        let forge = ExternalForge::new(HOST.to_owned(), config, Arc::clone(&login));
        match forge.read(HOST, &plan).await {
            Err(ReadError::Adapter(failed)) => assert_eq!(failed.kind, kind, "{program}"),
            read => panic!("{read:?}"),
        }
    }

    let flood = fake.forge_of(command("flood", "SECRET"));
    let failed = flood.read(HOST, &plan).await.unwrap().failed_branches;
    let [(_, ReadError::Adapter(failed))] = &failed[..] else {
        panic!("{failed:?}");
    };
    assert_eq!(failed.kind, FailedAs::BadAnswer);
    let limit = ANSWER_MAX_BYTES.to_string();
    assert!(failed.message.contains(&limit), "{}", failed.message);
}

// Covers: a merge reads the summary again and runs `act` only while the head
// is the commit the person saw, whatever the case of its hex, passing that
// commit on; a head that moved, a pull request merged already and an action
// the adapter doesn't list never reach `act`; and an error with exit 0 is a
// failure.
// Owner: forge adapters
#[tokio::test]
async fn a_merge_runs_only_at_the_commit_the_person_saw() {
    let state = |number, more| answer(number, more).to_string();
    let fake = Fake::new(
        r#","verbs":["detail"],"actions":["merge","ready"]"#,
        &format!(
            r#"case "$verb $request" in
act*'"number":4,'*) echo '{{"error":{{"kind":"failed","message":"Head changed."}}}}' ;;
act*) printf %s "$request" > "$dir/acted"; echo '{{}}' ;;
*'"number":1}}') echo '{open}' ;;
*'"number":2}}') echo '{moved}' ;;
*'"number":3}}') echo '{merged}' ;;
esac"#,
            open = state(1, json!({ "head_oid": HEAD })),
            moved = state(2, json!({ "head_oid": PUSHED })),
            merged = state(3, json!({ "state": "merged", "head_oid": HEAD })),
        ),
    );
    let forge = fake.forge();
    let merge = || ForgePullRequestAction::Merge {
        method: PullRequestMergeMethod::Squash,
        head_oid: HEAD.to_ascii_uppercase(),
    };

    let comment = ForgePullRequestAction::Comment { body: "hi".into() };
    for (number, action, says) in [
        (2, merge(), "0123456"),
        (3, merge(), "merged already"),
        (1, comment, "doesn't do that"),
        (4, ForgePullRequestAction::Ready, "Head changed."),
    ] {
        let refused = forge
            .act(&pr(number), action, /*seen*/ None)
            .await
            .unwrap_err();
        assert!(refused.message.contains(says), "{}", refused.message);
        assert!(!fake.dir.path().join("acted").exists(), "{says}");
    }

    forge.act(&pr(1), merge(), /*seen*/ None).await.unwrap();
    let acted: Value = serde_json::from_str(&fake.wrote("acted")).unwrap();
    let expected = json!({
        "host": HOST,
        "repo": { "owner": "group/sub", "name": "app" },
        "number": 1,
        "action": { "kind": "merge", "method": "squash", "head_oid": HEAD.to_ascii_uppercase() },
    });
    assert_eq!(acted, expected);
}

// Covers: a custom action reaches `act` only as `describe` offered it: an
// id it doesn't offer, a pinned one without the head the person saw, at a
// head that moved, or on a pull request whose state no longer offers it is
// refused before `act`; a pinned one sends the head and an unpinned one
// never does.
// Owner: forge adapters
#[tokio::test]
async fn a_custom_action_runs_only_as_offered() {
    let state = |number, more| answer(number, more).to_string();
    let fake = Fake::new(
        r#","custom_actions":[{"id":"merge_when_green","label":"Merge when the pipeline succeeds","pinned":true,"states":["open"]},{"id":"publish_when_green","label":"Publish when checks pass","states":["draft"]}]"#,
        &format!(
            r#"case "$verb $request" in
act*) printf %s "$request" > "$dir/acted"; echo '{{}}' ;;
*'"number":1}}') echo '{open}' ;;
*'"number":2}}') echo '{moved}' ;;
*'"number":3}}') echo '{draft}' ;;
esac"#,
            open = state(1, json!({ "head_oid": HEAD })),
            moved = state(2, json!({ "head_oid": PUSHED })),
            draft = state(3, json!({ "state": "draft", "head_oid": HEAD })),
        ),
    );
    let forge = fake.forge();
    let custom = |id: &str, head_oid: Option<&str>| ForgePullRequestAction::Custom {
        id: id.to_owned(),
        head_oid: head_oid.map(str::to_owned),
    };

    for (number, action, says) in [
        (1, custom("merge_now", Some(HEAD)), "doesn't offer"),
        (1, custom("merge_when_green", None), "head_oid"),
        (2, custom("merge_when_green", Some(HEAD)), "0123456"),
        (3, custom("merge_when_green", Some(HEAD)), "draft now"),
    ] {
        let refused = forge
            .act(&pr(number), action, /*seen*/ None)
            .await
            .unwrap_err();
        assert!(refused.message.contains(says), "{}", refused.message);
        assert!(!fake.dir.path().join("acted").exists(), "{says}");
    }

    for (number, action, sent) in [
        (
            1,
            custom("merge_when_green", Some(HEAD)),
            json!({ "kind": "custom", "id": "merge_when_green", "head_oid": HEAD }),
        ),
        (
            3,
            custom("publish_when_green", Some(PUSHED)),
            json!({ "kind": "custom", "id": "publish_when_green" }),
        ),
    ] {
        forge.act(&pr(number), action, /*seen*/ None).await.unwrap();
        let acted: Value = serde_json::from_str(&fake.wrote("acted")).unwrap();
        assert_eq!(acted["action"], sent);
    }
}

// Covers: the merge control keeps an action that can't be done, with why,
// while the adapter can merge the pull request, as rho's own methods show it
// anyway; without them it is a group like any other, left out with nothing to do in it.
// Owner: forge adapters
#[test]
fn the_merge_control_says_why_its_actions_are_unavailable() {
    let said = json!({ "custom_actions": [
        { "id": "force", "available": false, "reason": "Maintainers only." },
    ] });
    let said = read_detail(answer(1, said).to_string().as_bytes()).unwrap();
    for (actions, state, reasons, groups) in [
        (
            json!(["merge"]),
            PrState::Open,
            vec![Some("Maintainers only.")],
            1,
        ),
        (json!(["merge"]), PrState::Merged, vec![], 0),
        (json!([]), PrState::Open, vec![], 0),
    ] {
        let described = json!({
            "protocol": 1, "name": "Fake", "verbs": ["detail"], "actions": actions,
            "groups": [{ "id": "merge", "label": "Merge" }],
            "custom_actions": [{ "id": "force", "label": "Force", "group": "merge", "states": ["open", "merged"] }],
        });
        let described = read_description(described.to_string().as_bytes()).unwrap();
        let offers = Offers::try_from(described).unwrap();
        let custom = offered(&offers, state, &said.custom_actions, Vec::new());
        let shown: Vec<_> = custom
            .actions
            .iter()
            .map(|action| action.reason.as_deref())
            .collect();
        assert_eq!(
            (shown, custom.groups.len()),
            (reasons, groups),
            "{actions} {state:?}"
        );
    }
}

// Covers: clients get each custom action in its place: one naming a group
// `describe` doesn't list is on its own, `merge` is the merge control's
// group without being listed, a group whose actions are all unavailable is
// left out with them, order sorts within the forge's order, a state that
// doesn't offer an action leaves it out, and a cancel naming an action not
// offered is dropped.
// Owner: forge adapters
#[test]
fn custom_actions_take_their_groups_and_order() {
    let described = read_description(
        json!({
            "protocol": 1, "name": "Fake",
            "groups": [
                { "id": "publish", "label": "Publish", "order": 2 },
                { "id": "admin", "label": "Admin", "order": 1 },
            ],
            "custom_actions": [
                { "id": "auto_merge", "label": "Merge when the pipeline succeeds", "group": "merge" },
                { "id": "early_merge", "label": "Merge first", "group": "merge", "order": -1 },
                { "id": "lost", "label": "In no group", "group": "nowhere" },
                { "id": "force", "label": "Merge without approvals", "group": "admin", "destructive": true },
                { "id": "publish_auto", "label": "Publish when checks pass", "group": "publish" },
                { "id": "reopen", "label": "Reopen", "states": ["closed"] },
                { "id": "auto_merge", "label": "A second with the same id" },
            ],
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    let offers = Offers::try_from(described).unwrap();
    let said = read_detail(
        answer(
            1,
            json!({
                "custom_actions": [
                    { "id": "force", "available": false, "reason": "Maintainers only." },
                    { "id": "unknown", "available": false },
                ],
                "scheduled": [
                    { "label": "Merges when the pipeline succeeds", "cancel": "auto_merge" },
                    { "label": "Publishes", "cancel": "reopen" },
                ],
            }),
        )
        .to_string()
        .as_bytes(),
    )
    .unwrap();

    let custom = offered(&offers, PrState::Open, &said.custom_actions, said.scheduled);

    let actions: Vec<_> = custom
        .actions
        .iter()
        .map(|action| {
            (
                action.id.as_str(),
                action.group.as_deref(),
                action.available,
            )
        })
        .collect();
    assert_eq!(
        actions,
        [
            ("early_merge", Some("merge"), true),
            ("auto_merge", Some("merge"), true),
            ("lost", None, true),
            ("publish_auto", Some("publish"), true),
        ]
    );
    let groups: Vec<_> = custom
        .groups
        .iter()
        .map(|group| group.id.as_str())
        .collect();
    assert_eq!(groups, ["publish"]);
    let cancels: Vec<_> = custom
        .scheduled
        .iter()
        .map(|step| step.cancel.as_deref())
        .collect();
    assert_eq!(cancels, [Some("auto_merge"), None]);
    assert!(offers.actions.contains(&PullRequestActionKind::Custom));
}

// Covers: an adapter must give the head of an open pull request it can
// merge, and of one in a state it offers a pinned action for, which can't
// be done without it; and may leave out any other.
// Owner: forge adapters
#[test]
fn an_adapter_gives_each_head_it_acts_at() {
    let merge = &[PullRequestActionKind::Merge][..];
    for (actions, more, reads) in [
        (merge, json!({}), false),
        (merge, json!({ "state": "draft" }), false),
        (merge, json!({ "head_oid": HEAD }), true),
        (merge, json!({ "state": "merged" }), true),
        (&[], json!({}), true),
        (
            merge,
            json!({ "head_oid": HEAD, "repos": [app(Some(HEAD)), web(None)] }),
            false,
        ),
        (
            merge,
            json!({ "head_oid": HEAD, "repos": [app(Some(HEAD)), app(Some(PUSHED))] }),
            false,
        ),
        (&[], json!({ "repos": [app(None), web(None)] }), true),
    ] {
        let read = read_summary(answer(1, more.clone()).to_string().as_bytes()).unwrap();
        let read = summary(About::This(&pr(1)), read, &offers(true, actions));
        assert_eq!(read.is_ok(), reads, "{actions:?} {more}: {read:?}");
    }
    let described = json!({
        "protocol": 1, "name": "Fake",
        "custom_actions": [{ "id": "reopen", "label": "Reopen", "pinned": true, "states": ["closed"] }],
    });
    let described = read_description(described.to_string().as_bytes()).unwrap();
    let offers = Offers::try_from(described).unwrap();
    for (state, reads) in [("closed", false), ("open", true)] {
        let read = answer(1, json!({ "state": state })).to_string();
        let read = summary(
            About::This(&pr(1)),
            read_summary(read.as_bytes()).unwrap(),
            &offers,
        );
        assert_eq!(read.is_ok(), reads, "{state}: {read:?}");
    }
}

/// One repository of a pull request that changes several, at `head`.
fn app(head: Option<&str>) -> Value {
    json!({ "repo": { "owner": "group/sub", "name": "app" }, "head_oid": head })
}

/// Another repository of it, at `head`.
fn web(head: Option<&str>) -> Value {
    json!({ "repo": { "owner": "team", "name": "web" }, "head_oid": head })
}

// Covers: a pull request that changes several repositories shows clients
// its own head commit, each repository's head, and one `seen` that moves
// when any head does; a merge or a pinned action whose `seen` has moved,
// or that sends none, is refused before `act`, and one at what the person
// saw sends the adapter its own head and each repository's.
// Owner: forge adapters
#[tokio::test]
async fn a_pull_request_across_repositories_is_acted_on_at_every_head() {
    let fake = Fake::new(
        r#","verbs":["detail"],"actions":["merge"],"custom_actions":[{"id":"merge_when_green","label":"Merge when green","pinned":true}]"#,
        &format!(
            r#"web=$(cat "$dir/web")
case "$verb" in
act) printf %s "$request" > "$dir/acted"; echo '{{}}' ;;
*) printf '%s' '{}' | sed "s/WEB/$web/" ;;
esac"#,
            answer(
                1,
                json!({ "head_oid": HEAD, "repos": [app(Some(HEAD)), web(Some("WEB"))] })
            ),
        ),
    );
    let at_web = |head: &str| std::fs::write(fake.dir.path().join("web"), head).unwrap();
    let forge = &fake.forge();
    let shown = || async move {
        let plan = FetchPlan {
            links: vec![pr(1)],
            ..FetchPlan::default()
        };
        let batch = forge.read(HOST, &plan).await.unwrap();
        let [(_, Found::Pr(summary))] = &batch.links[..] else {
            panic!("{batch:?}");
        };
        PullRequestSummary::from(&**summary)
    };
    let heads = |web: &str| {
        vec![
            PullRequestRepoHead::new("group/sub", "app", HEAD),
            PullRequestRepoHead::new("team", "web", web),
        ]
    };
    at_web(HEAD);
    let before = shown().await;
    at_web(PUSHED);
    let after = shown().await;
    assert_eq!(
        (
            &before.head_oid,
            &before.repos,
            &after.head_oid,
            &after.repos
        ),
        (
            &HEAD.to_owned(),
            &heads(HEAD),
            &HEAD.to_owned(),
            &heads(PUSHED)
        ),
    );
    let seen = before.seen.clone().unwrap();
    assert_ne!(after.seen, before.seen, "a push to one repository moves it");
    let merge = || ForgePullRequestAction::Merge {
        method: PullRequestMergeMethod::Squash,
        head_oid: HEAD.to_owned(),
    };
    let custom = || ForgePullRequestAction::Custom {
        id: "merge_when_green".to_owned(),
        head_oid: Some(HEAD.to_owned()),
    };

    for (action, seen, says) in [
        (merge(), Some(seen.clone()), "changed"),
        (custom(), Some(seen.clone()), "changed"),
        (merge(), None, "seen"),
        (custom(), None, "seen"),
    ] {
        let refused = forge.act(&pr(1), action, seen).await.unwrap_err();
        assert!(refused.message.contains(says), "{}", refused.message);
    }
    assert!(!fake.dir.path().join("acted").exists());

    at_web(HEAD);
    let sent_heads = json!([app(Some(HEAD)), web(Some(HEAD))]);
    for (action, seen, sent) in [
        (
            merge(),
            seen.to_ascii_uppercase(),
            json!({ "kind": "merge", "method": "squash", "head_oid": HEAD, "repos": sent_heads }),
        ),
        (
            custom(),
            seen.clone(),
            json!({ "kind": "custom", "id": "merge_when_green", "head_oid": HEAD, "repos": sent_heads }),
        ),
    ] {
        forge.act(&pr(1), action, Some(seen)).await.unwrap();
        let acted: Value = serde_json::from_str(&fake.wrote("acted")).unwrap();
        assert_eq!(acted["action"], sent);
    }
}

// Covers: a merge or a pinned action goes ahead only at the heads the person
// saw: its own head, and `seen` exactly when the fresh summary lists the
// repositories; a `seen` the fresh summary has nothing to compare with, as
// when its adapter no longer lists them, is refused.
// Owner: forge adapters
#[test]
fn an_act_goes_ahead_only_at_the_heads_the_person_saw() {
    let read = |more: Value| {
        let read = read_summary(answer(1, more).to_string().as_bytes()).unwrap();
        summary(
            About::This(&pr(1)),
            read,
            &offers(true, &[PullRequestActionKind::Merge]),
        )
        .unwrap()
    };
    let one = read(json!({ "head_oid": HEAD }));
    let across = |web_head: &str| {
        read(json!({ "head_oid": HEAD, "repos": [app(Some(HEAD)), web(Some(web_head))] }))
    };
    let saw = across(HEAD).change.seen().unwrap();
    let upper = saw.to_ascii_uppercase();
    for (name, now, head, seen, goes) in [
        ("one repository", &one, HEAD, None, true),
        ("one repository, pushed", &one, PUSHED, None, false),
        (
            "no longer lists its repositories",
            &one,
            HEAD,
            Some(&*saw),
            false,
        ),
        ("across, as seen", &across(HEAD), HEAD, Some(&*saw), true),
        (
            "across, as seen in capitals",
            &across(HEAD),
            HEAD,
            Some(&*upper),
            true,
        ),
        (
            "across, another pushed",
            &across(PUSHED),
            HEAD,
            Some(&*saw),
            false,
        ),
        ("across, without seen", &across(HEAD), HEAD, None, false),
        (
            "across, own pushed",
            &across(HEAD),
            PUSHED,
            Some(&*saw),
            false,
        ),
    ] {
        let decided = external::may_act_at(now, head, seen, "merge");
        assert_eq!(decided.is_ok(), goes, "{name}: {decided:?}");
    }
}

// Covers: checks agree with the rollup: with none listed, one check stands
// for all of them; pending checks no list names are still to come, and a
// failed one no list names is added, so listed ones that all passed are
// never told as all; and an adapter that says
// nothing about checks has none, without saying there are none.
// Owner: forge adapters
#[test]
fn checks_never_read_better_than_the_rollup() {
    let passed = json!([{ "name": "test", "status": "passed" }]);
    let cases = [
        (json!({}), vec![], false),
        (json!({ "rollup": "none" }), vec![], false),
        (
            json!({ "rollup": "passing" }),
            vec![CheckStatus::Passed],
            false,
        ),
        (
            json!({ "rollup": "failing", "checks_total": 9 }),
            vec![CheckStatus::Failed],
            false,
        ),
        (
            json!({ "rollup": "pending", "checks": passed }),
            vec![CheckStatus::Passed],
            true,
        ),
        (
            json!({ "rollup": "failing", "checks": passed }),
            vec![CheckStatus::Failed, CheckStatus::Passed],
            false,
        ),
        (
            json!({ "rollup": "passing", "checks": passed, "checks_total": 2 }),
            vec![CheckStatus::Passed],
            true,
        ),
        (
            json!({ "checks": [
                { "name": "test", "status": "passed" },
                { "name": "lint", "status": "running" },
            ] }),
            vec![CheckStatus::Running, CheckStatus::Passed],
            false,
        ),
    ];
    for (more, statuses, to_come) in cases {
        let read = read_detail(answer(1, more.clone()).to_string().as_bytes()).unwrap();
        let read = detail(&pr(1), read, &offers(true, &[])).unwrap();
        let listed: Vec<_> = read.checks.iter().map(|check| check.status).collect();
        assert_eq!(
            (listed, read.checks_to_come()),
            (statuses, to_come),
            "{more}"
        );
        if more.get("checks").is_none() {
            // An adapter without `detail` shows the same.
            let read = detail_of(read.summary.clone(), &offers(false, &[]));
            let listed: Vec<_> = read.checks.iter().map(|check| check.status).collect();
            assert_eq!(listed.len(), read.checks_total as usize, "{more}");
        }
    }
}

/// A workspace whose `origin` is `group/sub/app` on [`HOST`].
fn workspace() -> TempDir {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "--quiet", "--initial-branch=fix"]);
    let origin = format!("git@{HOST}:group/sub/app.git");
    git(dir.path(), &["remote", "add", "origin", &origin]);
    dir
}

// Covers: a pull request on an adapter's host, linked by `#N`, reads
// through the adapter and then shows the URL the adapter gave, by which a
// client names it again; one without checks reads as unknown, never as none;
// a signed-out adapter's own words reach the client; and an entry's edit
// applies to the next read, what `describe` had said before included.
// Owner: PR service
#[tokio::test]
async fn a_linked_pull_request_reads_through_its_hosts_adapter() {
    let shown = answer(7, json!({}));
    let fake = Fake::new("", &format!("echo '{shown}'"));
    fake.write(
        "signed-out",
        "",
        r#"echo '{"error":{"kind":"signed_out","message":"Set TOKEN."}}'; exit 1"#,
    );
    let config = |program: &str| -> ForgesConfig {
        let text = format!("\"{HOST}\".command = [\"~/{program}\"]");
        toml_edit::de::from_str(&text).unwrap()
    };
    let entries = Arc::new(Mutex::new(config("adapter")));
    let read = Arc::clone(&entries);
    let forges = ForgeRegistry::for_daemon(fake.login()).following(Box::new(move || {
        Box::pin(std::future::ready(read.lock().unwrap().clone()))
    }));
    let service = PullRequests::open(&fake.dir.path().join("state"), forges);
    let (session, workspace) = (SessionId::new(), workspace());
    let inbox = service.inbox(&session, workspace.path());
    let link = |target: String| {
        let inbox = inbox.clone();
        async move { inbox.link(&target, LinkOrigin::User, NOW).await.unwrap() }
    };
    let url = format!("https://{HOST}/group/sub/app/pulls/7");

    let linked = link("#7".to_owned()).await;
    assert_eq!((linked.pr, linked.new), (pr(7), true));
    assert!(!link(linked.url).await.new, "its first URL names it again");
    service.tick(NOW).await;

    let view = service.view(&session, NOW);
    let shown = &view.linked[0];
    assert_eq!(shown.url, url);
    assert_eq!(shown.trouble, None);
    let summary = shown.summary.as_ref().unwrap();
    assert_eq!(
        (summary.title.as_str(), summary.rollup),
        ("Fix login", PullRequestRollup::Unknown)
    );
    assert!(!link(url).await.new, "the adapter's URL names it too");

    *entries.lock().unwrap() = config("signed-out");
    let later = NOW + 3_600_000;
    service.tick(later).await;
    assert_eq!(
        service.view(&session, later).linked[0].trouble,
        Some(PullRequestTrouble::Failed {
            message: "Set TOKEN.".to_owned()
        })
    );
}

// Covers: a link on an adapter's link hosts, or an id its pattern matches,
// names the pull request its `resolve` gives, on the adapter's host; a
// look-alike host isn't claimed; a claimed reference `resolve` answers null
// for is not found, never read as GitHub's; one two adapters claim is
// refused; other references keep rho's own forms. The link keeps the URL
// given only when no query or fragment, which may name the pull request, is
// cut from it.
// Owner: PR service
#[tokio::test]
async fn an_adapter_resolves_the_references_it_claims() {
    let resolves = |pattern: &str, hosts: &str, number: u32| {
        (
            format!(r#","verbs":["resolve"],"link_hosts":{hosts},"reference_pattern":"{pattern}""#),
            format!(
                r#"case "$request" in
*PR-404*) echo null ;;
*) echo '{{"repo":{{"owner":"team","name":"app"}},"number":{number}}}' ;;
esac"#
            ),
        )
    };
    let (offers, body) = resolves(
        "PR-[0-9]+",
        r#"["review.example.com","*.review.example.com"]"#,
        123,
    );
    let fake = Fake::new(&offers, &body);
    let (offers, body) = resolves("PR-9[0-9]*", "[]", 9);
    fake.write("other", &offers, &body);
    let text = format!(
        "\"{HOST}\".command = [\"~/adapter\"]\n\"other.example.com\".command = [\"~/other\"]"
    );
    let config: ForgesConfig = toml_edit::de::from_str(&text).unwrap();
    let forges = ForgeRegistry::for_daemon(fake.login()).following(Box::new(move || {
        Box::pin(std::future::ready(config.clone()))
    }));
    let workspace = TempDir::new().unwrap();
    let at = |pr: &str, url: &str| Ok((pr.to_owned(), url.to_owned()));
    // Named by what may be all that tells two links apart, it can't keep the
    // link less that.
    let made_up = at(
        "git.example.com/team/app#123",
        "https://git.example.com/team/app#123",
    );

    for (reference, expected) in [
        (
            " https://code.review.example.com/reviews/PR-123 ",
            at(
                "git.example.com/team/app#123",
                "https://code.review.example.com/reviews/PR-123",
            ),
        ),
        ("https://review.example.com/#/PR-123", made_up.clone()),
        ("https://review.example.com/?id=PR-123", made_up.clone()),
        ("PR-123", made_up),
        (
            "https://evilreview.example.com/team/app/pull/5",
            Err("invalid"),
        ),
        ("PR-404", Err("not found")),
        ("PR-95", Err("invalid")),
        (
            "https://github.com/acme/rho/pull/5",
            at(
                "github.com/acme/rho#5",
                "https://github.com/acme/rho/pull/5",
            ),
        ),
    ] {
        let named = target::resolve(&forges, reference, workspace.path(), &[]).await;
        let found = match named {
            Ok(named) => {
                let PrId { repo, number } = named.pr;
                let RepoId { host, owner, name } = repo;
                Ok((format!("{host}/{owner}/{name}#{number}"), named.url))
            }
            Err(PullRequestError::NotFound(_)) => Err("not found"),
            Err(PullRequestError::InvalidTarget(_)) => Err("invalid"),
            Err(other) => panic!("{reference}: {other}"),
        };
        assert_eq!(found, expected, "{reference}");
    }
}

// Covers: when `describe` fails, a reference the adapter may claim is never
// read as another forge's or repository's: what it last said still holds,
// and before it said anything rho refuses what may be its. A URL on a host with a forge of its own is that forge's alone: no other
// adapter is asked, or can claim it.
// Owner: PR service
#[tokio::test]
async fn a_failing_adapter_never_gives_its_references_away() {
    let offers = r#","verbs":["resolve"],"link_hosts":["review.example.com","github.com","ghe.example.com"],"reference_pattern":"team/[a-z]+#[0-9]+""#;
    let fake = Fake::new(
        offers,
        r#"echo '{"repo":{"owner":"team","name":"app"},"number":7}'"#,
    );
    let text = format!("\"{HOST}\".command = [\"~/adapter\"]\n\"ghe.example.com\".gh = \"gh\"");
    let read = |text: &str| -> ForgesConfig { toml_edit::de::from_str(text).unwrap() };
    let config = Arc::new(Mutex::new(read(&text)));
    let registry = || {
        let config = Arc::clone(&config);
        ForgeRegistry::for_daemon(fake.login()).following(Box::new(move || {
            Box::pin(std::future::ready(config.lock().unwrap().clone()))
        }))
    };
    let workspace = TempDir::new().unwrap();
    let host_of = |forges: ForgeRegistry, reference: &'static str| {
        let workspace = workspace.path();
        async move {
            let named = target::resolve(&forges, reference, workspace, &[]).await;
            let host = named.map(|named| named.pr.repo.host);
            (forges, host.map_err(|error| error.to_string()))
        }
    };

    let (told, host) = host_of(registry(), "team/app#7").await;
    assert_eq!(host.as_deref(), Ok(HOST));
    for (url, host) in [
        ("https://github.com/acme/rho/pull/5", "github.com"),
        ("https://ghe.example.com/acme/rho/pull/5", "ghe.example.com"),
    ] {
        let (_, found) = host_of(registry(), url).await;
        assert_eq!(found.as_deref(), Ok(host), "{url}");
    }

    let broken = "#!/bin/sh\ncat >/dev/null\necho x >> \"$HOME/asked\"\nexit 1\n";
    write_program(&fake.dir.path().join("adapter"), broken);
    let asked = || {
        std::fs::read_to_string(fake.dir.path().join("asked")).map_or(0, |all| all.lines().count())
    };
    tokio::time::pause();
    tokio::time::advance(external::DESCRIBED_FOR).await;
    tokio::time::resume();
    // An edit of another entry forgets nothing.
    *config.lock().unwrap() = read(&format!("{text}\n\"new.example.com\".gh = \"gh\""));
    // `resolve` fails, and rho says so.
    let (told, host) = host_of(told, "team/app#7").await;
    assert!(host.is_err(), "{host:?}");
    let (_, host) = host_of(told, "acme/rho#5").await;
    assert_eq!(host.as_deref(), Ok("github.com"));

    let (_, host) = host_of(registry(), "team/app#7").await;
    assert!(host.is_err_and(|why| why.contains(HOST)));
    for url in [
        "https://git.example.com/projects/team/repos/app/pull-requests/7",
        "https://review.example.com/7",
    ] {
        let (_, host) = host_of(registry(), url).await;
        assert!(host.is_err_and(|why| why.contains(HOST)), "{url}");
    }
    let before = asked();
    let (_, host) = host_of(registry(), "https://github.com/acme/rho/pull/5").await;
    assert_eq!(host.as_deref(), Ok("github.com"));
    assert_eq!(asked(), before, "a github.com link asked an adapter");
}

// Covers: the URL rho makes up for a link names it, and no other pull
// request, after a read gave its forge's: in its own session and in another,
// though the adapter claims its own host and its `resolve` doesn't know that
// URL. An owner the origin's URL holds encoded isn't the one it decodes to.
// On a host without an adapter, where rho makes none up, a URL of that form
// is some other page's in another session, whatever this one links.
// Owner: PR service
#[tokio::test]
async fn a_made_up_url_names_its_link_after_a_read() {
    let shown = |owner: &str, page: &str| {
        let url = format!("https://{HOST}/read/{page}");
        answer(
            7,
            json!({ "repo": { "owner": owner, "name": "app" }, "url": url }),
        )
    };
    let fake = Fake::new(
        &format!(r#","verbs":["resolve"],"link_hosts":["{HOST}"]"#),
        &format!(
            r#"case "$verb $request" in
resolve*pullrequest/7*) echo '{{"repo":{{"owner":"org/My Project","name":"app"}},"number":7}}' ;;
resolve*) echo null ;;
*My%20Project*) echo '{}' ;;
*) echo '{}' ;;
esac"#,
            shown("org/My%20Project", "encoded"),
            shown("org/My Project", "decoded"),
        ),
    );
    let service = PullRequests::open(&fake.dir.path().join("state"), served_by(&fake));
    let workspace = workspace();
    let origin = format!("https://{HOST}/org/My%20Project/app.git");
    git(workspace.path(), &["remote", "set-url", "origin", &origin]);
    let inbox = service.inbox(&SessionId::new(), workspace.path());
    let other = service.inbox(&SessionId::new(), workspace.path());
    let mut links = Vec::new();
    for (target, page) in [
        ("#7".to_owned(), "encoded"),
        (
            format!("https://{HOST}/org/_git/app/pullrequest/7?_a=files"),
            "decoded",
        ),
    ] {
        let linked = inbox.link(&target, LinkOrigin::User, NOW).await.unwrap();
        links.push((linked, format!("https://{HOST}/read/{page}")));
    }
    service.tick(NOW).await;

    for (linked, read) in links {
        for inbox in [&inbox, &other] {
            let named = inbox.resolve(&linked.url).await.unwrap();
            assert_eq!((&named.pr, &named.url), (&linked.pr, &read));
        }
    }

    let on_github = "https://github.com/acme/rho/pull/5";
    let linked = inbox.link(on_github, LinkOrigin::User, NOW).await;
    assert!(linked.unwrap().new);
    let page = other.resolve("https://github.com/acme/rho#5").await;
    assert!(matches!(page, Err(PullRequestError::InvalidTarget(_))));
}

// Covers: a URL that is no pull request's is never linked as one, though it
// has the form of those rho makes up, such as a line of a file: neither when
// `resolve` says it is none, nor on the host of an adapter without one.
// Owner: PR service
#[tokio::test]
async fn a_url_that_is_no_pull_requests_is_not_linked() {
    let url = format!("https://{HOST}/projects/TEAM/repos/app/browse/src/main.rs#12");
    for offers in [
        format!(r#","verbs":["resolve"],"link_hosts":["{HOST}"]"#),
        String::new(),
    ] {
        let fake = Fake::new(&offers, "echo null");
        let service = PullRequests::open(&fake.dir.path().join("state"), served_by(&fake));
        let (session, workspace) = (SessionId::new(), workspace());
        let inbox = service.inbox(&session, workspace.path());

        let refused = inbox.link(&url, LinkOrigin::User, NOW).await.unwrap_err();

        let as_expected = match refused {
            PullRequestError::NotFound(_) => !offers.is_empty(),
            PullRequestError::InvalidTarget(_) => offers.is_empty(),
            _ => false,
        };
        assert!(as_expected, "{offers}: {refused}");
        assert_eq!(service.view(&session, NOW).linked, []);
    }
}

/// The forges of a config whose one entry, [`HOST`]'s, is `fake`.
fn served_by(fake: &Fake) -> ForgeRegistry {
    let config: ForgesConfig =
        toml_edit::de::from_str(&format!("\"{HOST}\".command = [\"~/adapter\"]")).unwrap();
    ForgeRegistry::for_daemon(fake.login()).following(Box::new(move || {
        Box::pin(std::future::ready(config.clone()))
    }))
}

// Covers: a `reference_pattern` that is no expression by itself is refused,
// even when the anchors rho puts around it would make it one that matches
// part of a reference.
// Owner: forge adapters
#[test]
fn a_reference_pattern_is_whole_by_itself() {
    for (pattern, claimed) in [
        ("PR-[0-9]+", Some((true, false))),
        ("PR-1|PR-12", Some((true, false))),
        ("PR-12)|(?:x", None),
        ("PR-(", None),
    ] {
        let links = Links::read(Vec::new(), Some(pattern));
        let claims = links
            .ok()
            .map(|links| (links.claims("PR-12"), links.claims("PR-12 and more")));
        assert_eq!(claims, claimed, "{pattern}");
    }
}

// Covers: what an adapter leaves out reaches clients as not said, never as
// no checks, no review or no changes; counts it gives in full are sent as
// they are.
// Owner: forge adapters
#[test]
fn what_an_adapter_leaves_out_is_sent_as_not_said() {
    let all = json!({
        "additions": 3, "deletions": 0, "changed_files": 1, "rollup": "none", "review": "none",
    });
    let (unknown, none) = (PullRequestReview::Unknown, PullRequestReview::None);
    for (more, rollup, review, counts, incomplete) in [
        (
            json!({ "changed_files": 1 }),
            PullRequestRollup::Unknown,
            unknown,
            (0, 0, 1),
            true,
        ),
        (all, PullRequestRollup::None, none, (3, 0, 1), false),
    ] {
        let read = read_detail(answer(1, more).to_string().as_bytes()).unwrap();
        let detail = detail(&pr(1), read, &offers(true, &[])).unwrap();
        let sent = PullRequestDetail::from(&Detailed { detail, at: NOW });
        assert_eq!(
            (
                sent.summary.rollup,
                sent.review,
                (sent.additions, sent.deletions, sent.changed_files),
                sent.counts_incomplete,
            ),
            (rollup, review, counts, incomplete)
        );
    }
}

// Covers: a thread's `side` is sent as the adapter says it, and left out
// when it doesn't, or when there is no line for it to count.
// Owner: forge adapters
#[test]
fn a_threads_side_is_sent_as_the_adapter_says() {
    use rho_protocol::PullRequestThreadSide as Side;
    for (place, expected) in [
        (json!({ "line": 4, "side": "old" }), Some(Side::Old)),
        (json!({ "line": 4, "side": "new" }), Some(Side::New)),
        (json!({ "line": 4 }), None),
        (json!({ "side": "new" }), None),
    ] {
        let mut thread = json!({ "id": "1", "path": "a", "state": "open", "comments": [] });
        let fields = place.as_object().unwrap().clone();
        thread.as_object_mut().unwrap().extend(fields);
        let read = answer(1, json!({ "threads": [thread] })).to_string();
        let read = read_detail(read.as_bytes()).unwrap();
        let detail = detail(&pr(1), read, &offers(true, &[])).unwrap();
        let sent = PullRequestDetail::from(&Detailed { detail, at: NOW });
        assert_eq!(sent.threads[0].side, expected, "{place}");
    }
}

// Covers: a list is told how an adapter's open pull request stands as its
// summary says, and nothing of one whose summary doesn't say, or merged.
// Otherwise a list shows a conflict or an approval that is not there.
// Owner: forge adapters
#[test]
fn a_list_is_told_how_an_adapters_pull_request_stands() {
    let stands = json!({ "mergeable": "conflicting", "review": "approved" });
    let mut merged = stands.clone();
    merged["state"] = json!("merged");
    let conflicting = Some(PullRequestMergeable::Conflicting);
    for (more, expected) in [
        (stands, (conflicting, Some(PullRequestReview::Approved))),
        (json!({}), (None, None)),
        (merged, (None, None)),
    ] {
        let read = read_summary(answer(1, more.clone()).to_string().as_bytes()).unwrap();
        let read = summary(About::This(&pr(1)), read, &offers(true, &[])).unwrap();
        let sent = PullRequestSummary::from(&read);
        assert_eq!((sent.mergeable, sent.review), expected, "{more}");
    }
}

// Covers: a detail an adapter read before its forge had worked the merge out
// no longer answers once the summary says how it merges, so a watch hears of
// the conflict and a panel agrees with its row. One whose detail never says
// still answers, or each tick would read it again.
// Owner: forge adapters
#[test]
fn a_detail_read_too_early_to_say_whether_it_merges_is_read_again() {
    let offers = offers(true, &[]);
    let conflicting = answer(1, json!({ "mergeable": "conflicting" }));
    for (detailed, answers) in [
        (json!({ "mergeable": "undetermined" }), false),
        (json!({}), true),
    ] {
        let read = read_detail(answer(1, detailed.clone()).to_string().as_bytes()).unwrap();
        let mut snapshot = Snapshot::default();
        snapshot.saw_detail(detail(&pr(1), read, &offers).unwrap(), NOW);
        let read = read_summary(conflicting.to_string().as_bytes()).unwrap();
        snapshot.saw_summary(summary(About::This(&pr(1)), read, &offers).unwrap(), NOW);

        assert_eq!(snapshot.answer().is_some(), answers, "{detailed}");
    }
}
