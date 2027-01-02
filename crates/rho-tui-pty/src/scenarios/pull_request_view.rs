//! `/pr`: reading, merging, commenting on, linking and unlinking a pull
//! request, through an extension that asks a script over a folder of files.

use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

use anyhow::{ensure, Context, Result};

use super::{DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    env::{resolve_rho_binary, IsolatedHome},
    keys::Key,
    scenario::{Scenario, Step},
    PtyHarness,
};

/// Where the adapter's answers are, beside the workspace.
const FORGE: &str = "forge";

/// The head of the branch's pull request, before and after a push.
const FIRST: &str = "1111111b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c";
const PUSHED: &str = "2222222b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c";
/// Its head in the other repository it changes.
const ELSEWHERE: &str = "3333333b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c";

// Covers: `/pr` shows the branch's checks and threads; a merge needs an Enter
// typed after its question could be read, is refused once a commit was pushed
// that the view did not show, and happens once however often Enter is pressed,
// at its commit in each repository it changes; a comment left with Esc is
// still there and is sent as typed, with Up going by the rows on screen; `/pr
// <number>` links a pull request, Tab goes around, and it unlinks.
// Owner: interactive TUI (PTY)
pub(super) const SCENARIO: Scenario = Scenario::new(
    "pull_request_view",
    "Read, merge, comment on, link and unlink pull requests in /pr",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("hello"),
        Step::WaitText {
            text: "fixture response: hello",
            timeout: STREAM,
        },
        Step::Phase("read"),
        Step::SubmitText("/pr"),
        Step::WaitText {
            text: "src/router.py:42",
            timeout: STREAM,
        },
        Step::AssertText("unit tests"),
        Step::Phase("merge"),
        Step::Custom(merge),
        Step::Phase("comment"),
        Step::Key(Key::Char('c')),
        Step::WaitText {
            text: "Enter send",
            timeout: STREAM,
        },
        Step::TypeText("mind the gap"),
        Step::WaitText {
            text: "mind the gap",
            timeout: STREAM,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "mind the gap",
            timeout: STREAM,
        },
        Step::Key(Key::Char('c')),
        Step::WaitText {
            text: "mind the gap",
            timeout: STREAM,
        },
        // Wraps, so Up goes to the row above on screen.
        Step::Paste(" and the platform edge, and the doors as they close, and the step down to the platform, please"),
        Step::WaitText {
            text: "please",
            timeout: STREAM,
        },
        Step::Key(Key::Up),
        Step::Paste("XY"),
        Step::WaitText {
            text: "XY",
            timeout: STREAM,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "commented on #12",
            timeout: STREAM,
        },
        Step::Custom(|harness| {
            let comments = acts(harness, "comment")?;
            ensure!(
                comments.len() == 1
                    && comments[0].contains("mind the gap")
                    && !comments[0].contains("XYmind")
                    && !comments[0].contains("pleaseXY"),
                "the forge was asked for {comments:?}"
            );
            Ok(())
        }),
        Step::Phase("link"),
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "Esc close",
            timeout: STREAM,
        },
        Step::SubmitText("/pr 15"),
        Step::WaitText {
            text: "linked #15",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Title of 15",
            timeout: STREAM,
        },
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "Title of 12",
            timeout: STREAM,
        },
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "Title of 15",
            timeout: STREAM,
        },
        Step::Key(Key::Char('u')),
        Step::WaitText {
            text: "Enter unlink",
            timeout: STREAM,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "unlinked #15",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Title of 12",
            timeout: STREAM,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "Esc close",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup);

/// Starts a session that links #15, as an agent that reports: only those get
/// the pull request tools.
const START_CHILD: &str = concat!(
    r#"fixture sessions call [{"action":"new","agent":"pr-worker","workspace":"$WORKSPACE","prompt":"#,
    r#""fixture tools call [{\"tool\":\"codemode\",\"arguments\":{\"script\":"#,
    r#"\"result = call_tool('link_pull_request', {'pull_request': '#15'})\"}}]"},"#,
    r#"{"action":"wait","session":"$NEW","timeout_secs":30}]"#,
);

// Covers: in a session that started another, `/pr` lists the pull requests of
// both; typing filters them; Enter opens one and Esc goes back to the list;
// one that both link unlinks from the session its question names, and leaves
// the list with its last link.
// Owner: interactive TUI (PTY)
pub(super) const LIST: Scenario = Scenario::new(
    "pull_request_list",
    "List, filter, open and unlink the pull requests of a session and those it started in /pr",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText(START_CHILD),
        Step::WaitText {
            text: "sessions calls complete: 2",
            timeout: STREAM,
        },
        Step::Phase("link_over_the_list"),
        Step::SubmitText("/pr 15"),
        Step::WaitText {
            text: "linked #15",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "src/router.py:42",
            timeout: STREAM,
        },
        // It opened by itself, so keys work after a moment.
        Step::WaitText {
            text: "Esc back",
            timeout: STREAM,
        },
        Step::Phase("filter"),
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "Type to search",
            timeout: STREAM,
        },
        // On the row of the one it left.
        Step::AssertText("→ failing   #15"),
        Step::AssertText("Title of 12"),
        Step::AssertText("Title of 15"),
        Step::TypeText("of 15"),
        Step::WaitTextGone {
            text: "Title of 12",
            timeout: STREAM,
        },
        Step::Phase("open"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Esc back",
            timeout: STREAM,
        },
        Step::Phase("unlink_from_each"),
        Step::Key(Key::Char('u')),
        Step::WaitText {
            text: "Tab session",
            timeout: STREAM,
        },
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "from this session?",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Enter unlink",
            timeout: STREAM,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "unlinked #15",
            timeout: STREAM,
        },
        // The other session's link is left, and nothing else to choose.
        Step::Key(Key::Char('u')),
        Step::WaitText {
            text: "Enter unlink",
            timeout: STREAM,
        },
        Step::AssertTextGone("Tab session"),
        Step::Key(Key::Enter),
        Step::Phase("back_on_the_list"),
        Step::WaitText {
            text: "No matches",
            timeout: STREAM,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "Title of 12",
            timeout: STREAM,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "Type to search",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup);

// Covers: in a folder that is no repository and holds two, the status line
// names the open pull request of the one used last, `/pr` shows both and which repository
// each is of, and the one on screen merges though the session links neither,
// with no unlink offered.
// Owner: interactive TUI (PTY)
pub(super) const FOLDER: Scenario = Scenario::new(
    "pull_request_folder",
    "Read and merge in /pr the pull requests of the repositories a folder holds",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("hello"),
        Step::WaitText {
            text: "fixture response: hello",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "parcel #12",
            timeout: STREAM,
        },
        Step::Phase("read"),
        Step::SubmitText("/pr"),
        Step::WaitText {
            text: "src/router.py:42",
            timeout: STREAM,
        },
        Step::AssertText("Title of 12"),
        Step::AssertText("team/parcel"),
        Step::AssertText("m merge"),
        Step::AssertTextGone("u unlink"),
        Step::Phase("merge"),
        Step::Custom(merge),
        Step::Phase("next"),
        Step::Key(Key::Tab),
        Step::WaitText {
            text: "Title of 15",
            timeout: STREAM,
        },
        Step::AssertText("team/atlas"),
        // The other is merged, so this one stands for the folder now.
        Step::WaitText {
            text: "atlas #15",
            timeout: STREAM,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "Esc close",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup_folder);

// Covers: in a session alone, `/pr` opens on a list where the folder's
// repositories have more pull requests than the row of numbers shows; Enter
// opens one, and Esc goes back.
// Owner: interactive TUI (PTY)
pub(super) const FOLDER_LIST: Scenario = Scenario::new(
    "pull_request_folder_list",
    "List in /pr the pull requests of the many repositories a folder holds",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("hello"),
        Step::WaitText {
            text: "fixture response: hello",
            timeout: STREAM,
        },
        Step::Phase("list"),
        Step::SubmitText("/pr"),
        Step::WaitText {
            text: "Type to search",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "canal #21",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "dune #22",
            timeout: STREAM,
        },
        Step::AssertText("parcel #12"),
        Step::AssertText("atlas #15"),
        Step::Phase("open"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Esc back",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "src/router.py:42",
            timeout: STREAM,
        },
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "Type to search",
            timeout: STREAM,
        },
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "Type to search",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup_folder_of_many);

fn merge(harness: &mut PtyHarness) -> Result<()> {
    // Typed as one, so nobody read the question.
    harness.inject_bytes(b"m\r")?;
    harness.wait_for_text("Enter merge", STREAM)?;
    ensure!(acts(harness, "merge")?.is_empty(), "an early Enter merged");

    // A push the view has not seen.
    write_pull_request(&forge_of(harness)?, 12, "parcel", "open", PUSHED)?;
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("could not merge #12", STREAM)?;
    harness.wait_for_text(&PUSHED[..7], STREAM)?;
    ensure!(
        acts(harness, "merge")?.is_empty(),
        "a commit that was not shown merged"
    );

    harness.inject_key(&Key::Char('m'))?;
    harness.wait_for_text("Enter merge", STREAM)?;
    harness.inject_bytes(b"\r\r")?;
    harness.wait_for_text("merged #12", STREAM)?;
    let merges = acts(harness, "merge")?;
    ensure!(
        merges.len() == 1 && merges[0].contains(PUSHED) && merges[0].contains(ELSEWHERE),
        "the forge was asked for {merges:?}"
    );
    // The second Enter did not close the view either.
    harness.assert_screen_contains("Esc close")
}

/// The requests of `kind` the forge took.
fn acts(harness: &PtyHarness, kind: &str) -> Result<Vec<String>> {
    let log = std::fs::read_to_string(forge_of(harness)?.join("acts"))?;
    let kind = format!(r#""kind":"{kind}""#);
    Ok(log
        .lines()
        .filter(|act| act.contains(&kind))
        .map(str::to_owned)
        .collect())
}

/// The adapter's folder, beside the workspace.
fn forge_of(harness: &PtyHarness) -> Result<PathBuf> {
    let home = harness
        .working_directory()
        .and_then(Path::parent)
        .context("the workspace has a parent")?;
    Ok(home.join(FORGE))
}

fn setup(home: &IsolatedHome) -> Result<()> {
    set_up_forge(home)?;
    check_out(&home.workspace, "parcel")
}

/// The workspace is in no repository, and holds two.
fn setup_folder(home: &IsolatedHome) -> Result<()> {
    set_up_forge(home)?;
    write_pull_request(&home.path().join(FORGE), 15, "atlas", "open", FIRST)?;
    for repository in ["parcel", "atlas"] {
        let folder = home.workspace.join(repository);
        std::fs::create_dir(&folder)?;
        check_out(&folder, repository)?;
    }
    // The one used last stands for the folder.
    let head = File::options()
        .append(true)
        .open(home.workspace.join("atlas/.git/HEAD"))?;
    head.set_modified(SystemTime::UNIX_EPOCH)?;
    Ok(())
}

/// Two repositories more than [`setup_folder`]'s.
fn setup_folder_of_many(home: &IsolatedHome) -> Result<()> {
    setup_folder(home)?;
    for (repository, number) in [("canal", 21), ("dune", 22)] {
        let forge = home.path().join(FORGE);
        write_pull_request(&forge, number, repository, "open", FIRST)?;
        let folder = home.workspace.join(repository);
        std::fs::create_dir(&folder)?;
        check_out(&folder, repository)?;
    }
    Ok(())
}

fn set_up_forge(home: &IsolatedHome) -> Result<()> {
    let forge = home.path().join(FORGE);
    std::fs::create_dir(&forge)?;
    std::fs::write(forge.join("acts"), "")?;
    write_pull_request(&forge, 12, "parcel", "open", FIRST)?;
    write_pull_request(&forge, 15, "parcel", "open", FIRST)?;
    write_pull_request(&forge, 0, "parcel", "merged", PUSHED)?;
    let script = forge.join("adapter.sh");
    let dir = forge.display();
    std::fs::write(
        &script,
        format!(
            r#"request=$(cat)
case "$1 $request" in
act*)
  printf '%s\n' "$request" >> '{dir}/acts'
  case "$request" in
  *'"kind":"merge"'*) mv '{dir}/0.json' '{dir}/12.json' ;;
  esac
  echo '{{}}' ;;
*'"number":15'* | *'"name":"atlas"'*) cat '{dir}/15.json' ;;
*'"name":"canal"'*) cat '{dir}/21.json' ;;
*'"name":"dune"'*) cat '{dir}/22.json' ;;
*) cat '{dir}/12.json' ;;
esac
"#
        ),
    )?;
    connect_host(home, &script, &["comment", "merge"])
}

/// Turns on an extension that connects git.example.com through the shell script
/// `program`, which answers a verb with what it reads.
pub(super) fn connect_host(home: &IsolatedHome, program: &Path, actions: &[&str]) -> Result<()> {
    let extensions = home.rho_home().join("extensions");
    std::fs::create_dir_all(&extensions)?;
    let source = format!(
        r#"extension(
    name = "Fixture",
    version = "0.1.0",
    api = "experimental-1",
    runs = ["sh"],
    git_hosts = {{"git.example.com": {{"name": "Fixture", "actions": {actions:?}}}}},
)

def answer(verb, ask):
    return json.decode(run(["sh", {program:?}, verb], stdin = json.encode(ask)).out)

def branch(ask): return answer("branch", ask)
def summary(ask): return answer("summary", ask)
def detail(ask): return answer("detail", ask)
def act(ask): return answer("act", ask)
"#
    );
    std::fs::write(extensions.join("fixture.star"), source)?;
    let enabled = home
        .command(resolve_rho_binary()?)
        .args(["extensions", "enable", "fixture", "--yes"])
        .output()?;
    ensure!(
        enabled.status.success(),
        "{}",
        String::from_utf8_lossy(&enabled.stderr)
    );
    Ok(())
}

/// Makes `folder` a repository of `repository`, on the branch `fix`.
fn check_out(folder: &Path, repository: &str) -> Result<()> {
    let origin = format!("https://git.example.com/team/{repository}.git");
    for args in [
        &["init", "--quiet", "--initial-branch=fix"][..],
        &["remote", "add", "origin", &origin],
    ] {
        let git = Command::new("git")
            .args(args)
            .current_dir(folder)
            .status()
            .context("run git")?;
        ensure!(git.success(), "git {args:?} failed");
    }
    Ok(())
}

/// Has the adapter answer that a pull request is so. File 0 is the branch's
/// once it merged.
fn write_pull_request(
    forge: &Path,
    file: u32,
    repository: &str,
    state: &str,
    head_oid: &str,
) -> Result<()> {
    let number = if file == 0 { 12 } else { file };
    let pull_request = serde_json::json!({
        "repo": { "owner": "team", "name": repository },
        "number": number,
        "title": format!("Title of {number}"),
        "url": format!("https://git.example.com/team/{repository}/pulls/{number}"),
        "state": state,
        "rollup": "failing",
        "head_oid": head_oid,
        "repos": [
            { "repo": { "owner": "team", "name": repository }, "head_oid": head_oid },
            { "repo": { "owner": "team", "name": "depot" }, "head_oid": ELSEWHERE },
        ],
        "author": "maya",
        "head": "fix",
        "base": "main",
        "review": "required",
        "mergeable": "clean",
        "merge_methods": ["squash", "merge"],
        "checks": [
            { "name": "lint", "status": "passed" },
            { "name": "unit tests", "status": "failed" },
        ],
        "threads": [{
            "id": "t1",
            "path": "src/router.py",
            "line": 42,
            "state": "open",
            "comments": [{
                "id": "c1",
                "author": "ben",
                "at": "2026-12-21T20:00:00Z",
                "body": "Exactly 500 g?",
            }],
        }],
    });
    // Whole at once: the daemon may read it at any time.
    let new = forge.join(format!("{file}.json.new"));
    std::fs::write(&new, pull_request.to_string())?;
    std::fs::rename(new, forge.join(format!("{file}.json")))?;
    Ok(())
}
