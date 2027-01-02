use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use pretty_assertions::assert_eq;
use reqwest::{header::HeaderMap, StatusCode};
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpListener,
};

use rho_sessions::config::Releases;

use super::{when, LookupError, Repository, WINDOWS_ARCHIVE};

const ARCHIVE: &str = "rho-test.tar.gz";
const RESET: i64 = 1_798_060_441;

/// A stand-in for GitHub, whose website is at its root and its API at
/// `/api`: it answers each path in `answers`, and any other with 404.
async fn github(answers: HashMap<String, String>) -> (Repository, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let website = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut lines = BufReader::new(&mut stream).lines();
            let request = lines.next_line().await.unwrap().unwrap_or_default();
            while lines
                .next_line()
                .await
                .unwrap()
                .is_some_and(|line| !line.is_empty())
            {}
            let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
            let answer = answers
                .get(&path)
                .map_or("404 Not Found\r\n\r\n", String::as_str);
            seen.lock().unwrap().push(path);
            let answer = format!(
                "HTTP/1.1 {}",
                answer.replacen("\r\n", "\r\nConnection: close\r\n", 1)
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    let repository = Repository {
        api: format!("{website}/api"),
        website,
        archive: Some(ARCHIVE),
    };
    (repository, asked)
}

// Covers: the newest release offered is always a published rho release with
// this machine's files: from the website alone when its Latest is one, so
// the API's limit does not matter, and from the API's list when Latest is
// another crate's, a beta, has no files yet, or the website does not answer.
// Owner: update lookup
#[tokio::test]
async fn offers_only_a_complete_rho_release() {
    const NEW: &str = "rho-coding-agent-v3.1.0";
    const OLD: &str = "rho-coding-agent-v3.0.0";
    // Published as if it were stable.
    const MISMARKED: &str = "rho-coding-agent-v4.0.0-beta.2";
    let limited = || {
        format!("403 Forbidden\r\nx-ratelimit-remaining: 0\r\nx-ratelimit-reset: {RESET}\r\n\r\n")
    };
    let list = || {
        let release = |tag: &str, draft: bool, files: &[&str]| {
            let assets: Vec<_> = files.iter().map(|name| json!({ "name": name })).collect();
            let beta = tag.contains("-beta") && tag != MISMARKED;
            json!({ "tag_name": tag, "draft": draft, "prerelease": beta, "assets": assets })
        };
        let both = [ARCHIVE, "rho-test.tar.gz.sha256"];
        let releases = json!([
            release("rho-protocol-v9.0.0", false, &both),
            release("rho-coding-agent-v3.2.0", true, &both),
            release("rho-coding-agent-vbroken", false, &both),
            release(MISMARKED, false, &both),
            release("rho-coding-agent-v4.0.0-beta.1", false, &both),
            release(NEW, false, &[ARCHIVE]),
            release(OLD, false, &both),
        ]);
        format!("200 OK\r\n\r\n{releases}")
    };
    let limit = Err(LookupError::Limited { until: Some(RESET) });
    // What Latest names, whether its files are there, the API's answer, the
    // release found, and whether the API was asked.
    let cases = [
        (Some(NEW), true, limited(), Ok(NEW.to_owned()), false),
        (
            Some("rho-protocol-v9.0.0"),
            true,
            list(),
            Ok(OLD.to_owned()),
            true,
        ),
        (Some(NEW), false, list(), Ok(OLD.to_owned()), true),
        (Some(MISMARKED), true, list(), Ok(OLD.to_owned()), true),
        (None, false, list(), Ok(OLD.to_owned()), true),
        (None, false, limited(), limit, true),
        (
            None,
            false,
            "200 OK\r\n\r\n[]".to_owned(),
            Err(LookupError::NoRelease),
            true,
        ),
    ];
    for (latest, files, api, expected, asks_api) in cases {
        let case = format!("{latest:?} {files} {api}");
        let mut answers = HashMap::from([("/api/releases?per_page=100&page=1".to_owned(), api)]);
        if let Some(tag) = latest {
            answers.insert(
                "/releases/latest".to_owned(),
                format!("302 Found\r\nLocation: https://github.com/x/releases/tag/{tag}\r\n\r\n"),
            );
            if files {
                for file in [ARCHIVE, "rho-test.tar.gz.sha256"] {
                    answers.insert(
                        format!("/releases/download/{tag}/{file}"),
                        "302 Found\r\nLocation: https://files.invalid/\r\n\r\n".to_owned(),
                    );
                }
            }
        }
        let (github, asked) = github(answers).await;

        let found = github.newest_tag(Releases::Stable).await;

        let asked_api = asked
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.starts_with("/api"));
        assert_eq!((found, asked_api), (expected, asks_api), "{case}");
    }
}

// Covers: where betas count, the highest version with its files is the newest,
// whatever the tags' order: a beta over the stable release that came out
// after it, 4.0.0 over its betas, and neither one that is still uploading.
// An answer that says nothing of the tags or of a file is an error, never an
// older release.
// Owner: update lookup
#[tokio::test]
async fn the_newest_beta_is_the_highest_complete_version() {
    const TAGS: &str = "/api/git/matching-refs/tags/rho-coding-agent-v";
    let (beta_2, beta_10) = ("4.0.0-beta.2", "4.0.0-beta.10");
    let unavailable = "503 Service Unavailable\r\n\r\n";
    let (there, gone) = (
        "302 Found\r\nLocation: https://files.invalid/\r\n\r\n",
        "404 Not Found\r\n\r\n",
    );
    // Each tag's version and what the website answers for its files, or what
    // the API answers instead, and the version found.
    type Tags<'a> = Result<&'a [(&'a str, &'a str)], &'a str>;
    let cases: [(Tags<'_>, Result<&str, LookupError>); 6] = [
        (
            Ok(&[(beta_10, there), (beta_2, there), ("3.46.1", there)]),
            Ok(beta_10),
        ),
        (Ok(&[(beta_10, gone), (beta_2, there)]), Ok(beta_2)),
        (Ok(&[("4.0.0", there), (beta_10, there)]), Ok("4.0.0")),
        (
            Ok(&[("3.46.0", gone), ("broken", there)]),
            Err(LookupError::NoRelease),
        ),
        (
            Ok(&[(beta_10, unavailable), (beta_2, there)]),
            Err(LookupError::Answered(StatusCode::SERVICE_UNAVAILABLE)),
        ),
        (
            Err(unavailable),
            Err(LookupError::Answered(StatusCode::SERVICE_UNAVAILABLE)),
        ),
    ];
    for (tags, expected) in cases {
        let mut answers = HashMap::from([(
            "/releases/latest".to_owned(),
            "302 Found\r\nLocation: /tag/rho-coding-agent-v3.46.0\r\n\r\n".to_owned(),
        )]);
        let listed = tags.map_or_else(str::to_owned, |tags| {
            let refs: Vec<_> = tags
                .iter()
                .map(|(version, _)| json!({ "ref": format!("refs/tags/rho-coding-agent-v{version}") }))
                .collect();
            format!("200 OK\r\n\r\n{}", json!(refs))
        });
        answers.insert(TAGS.to_owned(), listed);
        for (version, answer) in tags.unwrap_or_default() {
            for archive in [ARCHIVE, WINDOWS_ARCHIVE] {
                for suffix in ["", ".sha256"] {
                    answers.insert(
                        format!("/releases/download/rho-coding-agent-v{version}/{archive}{suffix}"),
                        (*answer).to_owned(),
                    );
                }
            }
        }
        let (mut github, _) = github(answers).await;
        let expected = expected.map(|version| format!("rho-coding-agent-v{version}"));

        // A machine that builds rho itself gets no draft either.
        for archive in [Some(ARCHIVE), None] {
            github.archive = archive;
            let found = github.newest_tag(Releases::Beta).await;
            assert_eq!(found, expected, "{archive:?} {tags:?}");
        }
    }
}

// Covers: only an answer that says it is GitHub's limit is reported as one,
// with the time GitHub gives, while a proxy's bare 403 is not.
// Owner: update lookup
#[test]
fn tells_the_limit_from_other_answers() {
    const NOW: i64 = 1_000;
    type Headers = &'static [(&'static str, &'static str)];
    let cases: [(u16, Headers, LookupError); 6] = [
        (
            403,
            &[
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "2000"),
            ],
            LookupError::Limited { until: Some(2000) },
        ),
        (
            429,
            &[("x-ratelimit-remaining", "0")],
            LookupError::Limited { until: None },
        ),
        (
            403,
            &[
                ("x-ratelimit-remaining", "40"),
                ("x-ratelimit-reset", "2000"),
                ("retry-after", "60"),
            ],
            LookupError::Limited { until: Some(1060) },
        ),
        (
            403,
            &[("x-ratelimit-remaining", "40")],
            LookupError::Answered(StatusCode::FORBIDDEN),
        ),
        (403, &[], LookupError::Answered(StatusCode::FORBIDDEN)),
        (
            503,
            &[("retry-after", "60")],
            LookupError::Answered(StatusCode::SERVICE_UNAVAILABLE),
        ),
    ];
    for (status, headers, expected) in cases {
        let map: HeaderMap = headers
            .iter()
            .map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap()))
            .collect();
        assert_eq!(
            LookupError::answered(StatusCode::from_u16(status).unwrap(), &map, NOW),
            expected,
            "{status} {headers:?}"
        );
    }
}

// Covers: the time to try again is in the given zone, names its offset, and
// is never before the limit ends.
// Owner: update lookup
#[test]
fn the_time_to_try_again_is_local_and_not_too_early() {
    let zone = chrono::FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
    // 02:44:01 there.
    assert_eq!(when(Some(RESET), &zone), "after 02:45 (UTC+05:30)");
    assert_eq!(when(None, &zone), "in an hour");
}
