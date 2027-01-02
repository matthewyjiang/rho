use std::{
    io::Write as _,
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{ForgeDiffMethod, HostStreamEnd, LeftOutFile, LeftOutWhy},
    BuildId, Client, ClientHello, ClientInfo, DaemonInfo, DaemonStatus, HostService,
    JobListResponse, ProtocolVersion, RestartCost, Service, SettingsService,
};
use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;
use crate::app::daemon_host::{machine_forge::tests::with_config, machine_test_support::*};
use rho_tui_pty::{process_is_running, write_program};

const HEAD: &str = "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c";
const BASE: &str = "ba5e";
const MOVED: &str = "0ba5e";
const PUSHED: &str = "0123456789abcdef0123456789abcdef01234567";
const MIB: u64 = 1 << 20;

/// A machine whose `gh` answers for pull request 7 of acme/app: the base and
/// head it has at each look, then the last one's; what `compare` does; and its
/// list of files.
struct GitHub {
    dir: TempDir,
}

impl GitHub {
    fn new(looks: &[[&str; 2]], changed_files: u64, compare: &str, files: &Value) -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().display();
        let lines: String = looks
            .iter()
            .map(|[base, head]| {
                let look = json!({
                    "base": { "sha": base },
                    "head": { "sha": head },
                    "changed_files": changed_files,
                });
                format!("{look}\n")
            })
            .collect();
        std::fs::write(dir.path().join("looks"), lines).unwrap();
        for (at, page) in files.as_array().unwrap().chunks(100).enumerate() {
            let name = format!("files-{}", at + 1);
            std::fs::write(dir.path().join(name), json!(page).to_string()).unwrap();
        }
        write_program(
            &dir.path().join("gh"),
            &format!(
                r#"#!/bin/sh
cd '{path}'
echo "$*" >> asked
case "$3" in
repos/acme/app/pulls/7) look=$(grep -c 'pulls/7$' asked); [ $look -le {looks} ] || look={looks}; sed -n "${{look}}p" looks ;;
*'files?per_page=100&page='*) cat "files-${{3##*=}}" 2>/dev/null || echo '[]' ;;
repos/acme/app/compare/ba5e...*) {compare} ;;
*) exit 9 ;;
esac
"#,
                looks = looks.len()
            ),
        );
        Self { dir }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn machine(&self) -> Machine {
        let path = format!("{}:/usr/bin:/bin", self.dir.path().display());
        machine_in(&[("PATH", path.as_str())])
    }
}

fn params(host: &str, limit: u64) -> ForgeDiffParams {
    ForgeDiffParams::new(PullRequestId::new(host, "acme", "app", 7), limit)
}

/// What the call answers, its stream read out.
#[derive(Debug, PartialEq)]
struct Read {
    head_oid: String,
    files: u64,
    left_out: Vec<LeftOutFile>,
    patch: Vec<u8>,
    end: HostStreamEnd,
}

async fn read(machine: &Machine, host: &str, limit: u64) -> Result<Read, RpcError> {
    let caller = caller();
    let answer = diff(machine, caller.clone(), params(host, limit)).await?;
    let ForgeDiff::Patch {
        head_oid,
        files,
        left_out,
        stream,
        ..
    } = answer
    else {
        panic!("no patch: {answer:?}");
    };
    let (patch, end) = read_out(&caller, stream).await;
    Ok(Read {
        head_oid,
        files,
        left_out,
        patch,
        end,
    })
}

// Covers: GitHub's diff is read by the pull request's own commits and goes
// out byte for byte, text that isn't UTF-8 included. Past the limit the
// stream ends truncated at a whole file and the answer names the rest. A
// limit past the most is refused before gh runs.
// Owner: daemon host calls.
#[tokio::test]
async fn githubs_diff_goes_out_untouched_up_to_the_limit() {
    let github = GitHub::new(&[[BASE, HEAD]], 2, "cat diff", &json!([]));
    let one = b"diff --git a/one b/one\n--- a/one\n+++ b/one\n@@ -1 +1 @@\n-a\n+\xff\r\n";
    let two = b"diff --git a/two b/two\n--- a/two\n+++ b/two\n@@ -1 +1,2 @@\n-a\n+b\n+c\n";
    let whole = [&one[..], two].concat();
    std::fs::write(github.at("diff"), &whole).unwrap();
    let machine = github.machine();

    let refused = read(&machine, "github.com", FORGE_DIFF_MAX_BYTES + 1).await;
    assert_eq!(
        refused.map_err(|error| error.code),
        Err(ErrorCode::InvalidParams.code())
    );
    assert!(!github.at("asked").exists(), "gh ran");

    let expected = |patch: &[u8], left_out, end| Read {
        head_oid: HEAD.to_owned(),
        files: 2,
        left_out,
        patch: patch.to_vec(),
        end,
    };
    assert_eq!(
        read(&machine, "GitHub.com", whole.len() as u64).await,
        Ok(expected(&whole, Vec::new(), HostStreamEnd::Done))
    );
    let two = LeftOutFile::new("two", 2, 1, LeftOutWhy::Limit);
    assert_eq!(
        read(&machine, "github.com", whole.len() as u64 - 1).await,
        Ok(expected(one, vec![two], HostStreamEnd::Truncated))
    );
    let asked = std::fs::read_to_string(github.at("asked")).unwrap();
    assert_eq!(
        asked.lines().take(2).collect::<Vec<_>>(),
        [
            "api --hostname=github.com repos/acme/app/pulls/7".to_owned(),
            format!("api --hostname=github.com repos/acme/app/compare/ba5e...{HEAD} --header=Accept: application/vnd.github.diff"),
        ]
    );
}

/// What git makes of `patch`: each file's added and deleted lines and its
/// path, then what else happens to files.
fn as_git_reads(patch: &[u8]) -> String {
    // In a repository, git skips the files outside the folder it runs in.
    let nowhere = TempDir::new().unwrap();
    let mut git = Command::new("git")
        .current_dir(nowhere.path())
        .args(["-c", "core.quotepath=off"])
        .args(["apply", "--numstat", "--summary", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    git.stdin.take().unwrap().write_all(patch).unwrap();
    let output = git.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

// Covers: when GitHub refuses the diff, or gives one with fewer or more
// files than the pull request changes, its list of files makes a patch git
// reads as the same files with the same counts: added, deleted, renamed and
// empty ones, and paths with spaces, quotes and other letters. A file whose
// text the list lacks, or holds in part, and one that only moved, changed
// its mode or is binary, is named as left out, and files past the list's end
// are still counted. gh failing on its own fails the call.
// Owner: daemon host calls.
#[tokio::test]
async fn the_list_of_files_stands_in_for_a_diff_github_refuses() {
    let file = |status: &str, name: &str, additions: u64, deletions: u64| {
        json!({
            "status": status,
            "filename": name,
            "additions": additions,
            "deletions": deletions,
        })
    };
    let with = |mut file: Value, field: &str, value: &str| {
        file[field] = value.into();
        file
    };
    let files = json!([
        with(
            file("added", "caf\u{e9} 1.txt", 2, 0),
            "patch",
            "@@ -0,0 +1,2 @@\n+diff --git a/x b/x\n+b\n\\ No newline at end of file"
        ),
        with(
            file("removed", "a \"quoted\"\\name", 0, 1),
            "patch",
            "@@ -1 +0,0 @@\n-a"
        ),
        file("modified", "large.ll", 7000, 11),
        with(
            file("renamed", "new name", 0, 0),
            "previous_filename",
            "old name"
        ),
        with(
            with(
                file("renamed", "src/b.rs", 1, 1),
                "previous_filename",
                "src/a.rs"
            ),
            "patch",
            "@@ -1 +1 @@\n-a\n+b"
        ),
        with(
            file("added", "empty", 0, 0),
            "sha",
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        ),
        with(file("added", "new.png", 0, 0), "sha", HEAD),
        with(file("modified", "image.png", 0, 0), "sha", HEAD),
        file("modified", "mode alone", 0, 0),
        with(
            file("modified", "part.rs", 9, 0),
            "patch",
            "@@ -1 +1,2 @@\n a\n+b"
        ),
        file("removed", "large link", 0, 8000),
        with(
            file("added", "large link", 1, 0),
            "patch",
            "@@ -0,0 +1 @@\n+to"
        ),
    ]);
    let too_long = "echo '{\"status\":\"422\"}'; echo 'gh: The diff is taking too long to generate. (HTTP 422)' >&2; exit 1";
    for (changed_files, compare) in [
        (3500, too_long),
        (3500, "echo '<html>'; echo 'gh: HTTP 502' >&2; exit 1"),
        (3500, "echo 'diff --git a/one b/one'"),
        (11, "seq 12 | sed 's|.*|diff --git a/& b/&|'"),
    ] {
        let github = GitHub::new(&[[BASE, HEAD]], changed_files, compare, &files);
        let Read {
            patch, left_out, ..
        } = &read(&github.machine(), "github.com", MIB).await.unwrap();
        assert_eq!(
            as_git_reads(patch),
            "2\t0\tcaf\u{e9} 1.txt
0\t1\t\"a \\\"quoted\\\"\\\\name\"
1\t1\tsrc/b.rs
0\t0\tempty
 create mode 100644 caf\u{e9} 1.txt
 delete mode 100644 a \"quoted\"\\name
 rename src/{a.rs => b.rs} (0%)
 create mode 100644 empty
"
        );
        let no_text = |path, additions, deletions| {
            LeftOutFile::new(path, additions, deletions, LeftOutWhy::NoText)
        };
        assert_eq!(
            *left_out,
            [
                no_text("large.ll", 7000, 11),
                no_text("new name", 0, 0),
                no_text("new.png", 0, 0),
                no_text("image.png", 0, 0),
                no_text("mode alone", 0, 0),
                no_text("part.rs", 9, 0),
                no_text("large link", 1, 8000)
            ]
        );
    }
    let github = GitHub::new(&[[BASE, HEAD]], 3500, too_long, &files);
    let answer = read(&github.machine(), "github.com", MIB).await.unwrap();
    assert_eq!((answer.files, answer.end), (3500, HostStreamEnd::Done));

    let offline = "echo 'error connecting to api.github.com' >&2; exit 1";
    let github = GitHub::new(&[[BASE, HEAD]], 1, offline, &files);
    let failed = read(&github.machine(), "github.com", MIB)
        .await
        .unwrap_err();
    assert_eq!(
        (failed.code, failed.message.as_str()),
        (
            ErrorCode::HostCallFailed.code(),
            "error connecting to api.github.com"
        )
    );
}

// Covers: the list is read to its end though it has more entries than the
// pull request changes files, as when one turned into a link, whose two
// entries are one file even on two pages.
// Owner: daemon host calls.
#[tokio::test]
async fn the_list_is_read_past_the_count_of_files() {
    let entry = |status: &str, name: &str| {
        json!({
            "status": status,
            "filename": name,
            "additions": 0,
            "deletions": 0,
            "sha": "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
        })
    };
    let mut entries: Vec<_> = (0..99).map(|at| entry("added", &format!("{at}"))).collect();
    entries.extend([entry("removed", "link"), entry("added", "link")]);
    let refused = "echo 'gh: No. (HTTP 422)' >&2; exit 1";
    let github = GitHub::new(&[[BASE, HEAD]], 100, refused, &json!(entries));

    let read = read(&github.machine(), "github.com", MIB).await.unwrap();

    assert_eq!((read.files, read.left_out), (100, Vec::new()));
    let link = b"diff --git a/link b/link\ndeleted file mode 100644\ndiff --git a/link b/link\nnew file mode 100644\n";
    assert!(read.patch.ends_with(link));
}

// Covers: the list of files names no commits, so a push, or a base that
// moves, while it is read makes it read again, and the answer names the head
// that stayed; after a second move the call fails rather than name a commit
// the patch isn't of.
// Owner: daemon host calls.
#[tokio::test]
async fn a_move_while_the_list_is_read_reads_it_again() {
    let refused = "echo 'gh: No. (HTTP 406)' >&2; exit 1";
    for (looks, head, lists) in [
        (
            &[[BASE, HEAD], [BASE, PUSHED], [BASE, PUSHED]],
            Some(PUSHED),
            2,
        ),
        (&[[BASE, HEAD], [BASE, PUSHED], [BASE, HEAD]], None, 2),
        (&[[BASE, HEAD], [MOVED, HEAD], [MOVED, HEAD]], Some(HEAD), 2),
    ] {
        let github = GitHub::new(looks, 1, refused, &json!([]));
        let answer = read(&github.machine(), "github.com", MIB).await;
        let answered = answer.map(|read| read.head_oid);
        assert_eq!(answered.ok().as_deref(), head);
        let asked = std::fs::read_to_string(github.at("asked")).unwrap();
        assert_eq!(asked.matches("/files?per_page=100&page=1\n").count(), lists);
    }
}

// Covers: an adapter that lists `diff` answers with its own patch, cut to
// the limit, and what it left out, though the patch lost its last newline;
// one that counts fewer files than it
// gives, or whose patch isn't git's, is reported; one without the verb
// answers `unsupported` and is never asked.
// Owner: daemon host calls.
#[tokio::test]
async fn an_adapter_reads_the_changes_when_it_can() {
    let dir = TempDir::new().unwrap();
    let one = "diff --git a/one b/one\nnew file mode 100644\n";
    let two = "diff --git a/two b/two\nnew file mode 100644\n";
    let answer = |files: u64, patch: &str| {
        json!({
            "head_oid": HEAD,
            "files": files,
            "patch": patch,
            "left_out": [{ "path": "big", "additions": 5, "deletions": 1, "why": "no_text" }],
        })
    };
    for (name, answer) in [
        ("right", answer(4, format!("{one}{two}").trim_end())),
        ("few", answer(1, one)),
        ("odd", answer(4, "--- a/one\n")),
    ] {
        std::fs::write(dir.path().join(name), answer.to_string()).unwrap();
    }
    let adapter = dir.path().join("adapter");
    write_program(
        &adapter,
        &format!(
            r#"#!/bin/sh
cd '{}'
case "$1 $2" in
"without describe") echo '{{"protocol":1,"name":"Fake"}}' ;;
*describe) echo '{{"protocol":1,"name":"Fake","verbs":["diff"]}}' ;;
*) cat > "$1.asked"; cat "$1" ;;
esac
"#,
            dir.path().display()
        ),
    );
    let config: String = ["right", "few", "odd", "without"]
        .map(|name| {
            format!(
                "\"{name}.example.com\".command = [\"{}\", \"{name}\"]\n",
                adapter.display()
            )
        })
        .concat();
    let home = dir.path().to_str().unwrap();
    let machine = with_config(
        machine_in(&[("HOME", home), ("PATH", "/usr/bin:/bin")]),
        &config,
    );

    let limit = one.len() as u64;
    assert_eq!(
        read(&machine, "right.example.com", limit).await,
        Ok(Read {
            head_oid: HEAD.to_owned(),
            files: 4,
            left_out: vec![
                LeftOutFile::new("two", 0, 0, LeftOutWhy::Limit),
                LeftOutFile::new("big", 5, 1, LeftOutWhy::NoText),
            ],
            patch: one.into(),
            end: HostStreamEnd::Truncated,
        })
    );
    let whole = read(&machine, "right.example.com", MIB).await.unwrap();
    assert_eq!(whole.patch, [one, two].concat().into_bytes());
    let asked = std::fs::read(dir.path().join("right.asked")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&asked).unwrap(),
        json!({
            "host": "right.example.com",
            "repo": { "owner": "acme", "name": "app" },
            "number": 7,
        })
    );
    for host in ["few.example.com", "odd.example.com"] {
        let wrong = read(&machine, host, MIB).await.map_err(|error| error.code);
        assert_eq!(wrong, Err(ErrorCode::HostCallFailed.code()), "{host}");
    }
    let without = diff(&machine, caller(), params("without.example.com", MIB)).await;
    assert_eq!(without, Ok(ForgeDiff::Unsupported));
    assert!(!dir.path().join("without.asked").exists());
}

/// A daemon that serves host calls alone.
struct Hosting(Machine);

impl SettingsService for Hosting {}

impl Service for Hosting {
    fn refused_newer(&self, _: ProtocolVersion) -> RestartCost {
        unreachable!("the client speaks this version")
    }

    fn skewed(&self, _: &ClientInfo, _: &BuildId) -> RestartCost {
        unreachable!("the client is of this build")
    }

    fn identity(&self) -> rho_protocol::DaemonIdentity {
        rho_protocol::DaemonIdentity::new(
            rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
            "test",
        )
    }

    async fn status(&self) -> DaemonStatus {
        unreachable!("the client asks for no status")
    }

    async fn list_jobs(&self) -> JobListResponse {
        unreachable!("the client asks for no jobs")
    }

    async fn stop(&self) {}

    async fn restart(&self) {}

    fn host(&self) -> &impl HostService {
        &self.0
    }
}

// Covers: a client that leaves while the forge is read ends the `gh`
// reading for it and what that started, not at the deadline.
// Owner: daemon host calls.
#[tokio::test]
async fn a_client_that_leaves_ends_the_gh_reading_for_it() {
    let hang = "sleep 1000 & echo $! > pid; wait";
    let github = GitHub::new(&[[BASE, HEAD]], 1, hang, &json!([]));
    let pipe = github.at("pid");
    let made = Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let started = tokio::task::spawn_blocking(move || std::fs::read_to_string(pipe));

    let service = Arc::new(Hosting(github.machine()));
    let (stream, served) = tokio::io::duplex(64 * 1024);
    let info = DaemonInfo {
        version: "test".into(),
        pid: 0,
        build: BuildId::of_this_crate(),
    };
    let served = tokio::spawn(async move {
        rho_protocol::serve_connection(served, &info, service, std::future::pending()).await
    });
    let hello = ClientHello::frontend(ClientInfo {
        name: "test".into(),
        version: "0".into(),
    });
    let (client, notifications, _) = Client::handshake(stream, hello).await.unwrap();
    let asked = tokio::spawn(async move {
        let params = params("github.com", MIB);
        client.request::<ForgeDiffMethod>(&params).await
    });
    let pid: i32 = started.await.unwrap().unwrap().trim().parse().unwrap();

    asked.abort();
    drop((asked.await, notifications));

    // The connection ends once its calls have.
    let ended = tokio::time::timeout(super::super::FORGE_DEADLINE / 2, served).await;
    ended
        .expect("the call outlived its client")
        .unwrap()
        .unwrap();
    // Killed already; the kernel may take a moment to say so.
    while process_is_running(pid) {
        tokio::task::yield_now().await;
    }
}
