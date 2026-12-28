use std::sync::Arc;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::{
    app::pull_requests::{
        reader::Reader,
        reads::{read_into, Read, Reads},
        ForgeRegistry,
    },
    executable::write_program,
    process_tree::process_is_running,
};

// Covers: things read together don't share one deadline when they can't all
// run at once, so those behind a read that hangs are still read. After two
// reads in a row without any answer the rest fails unasked, or it would wait a
// deadline for each.
// Owner: GitLab provider
#[tokio::test]
async fn what_waits_behind_a_hung_read_is_read_until_two_hung() {
    for (hung_reads, answered) in [(1, true), (2, false)] {
        let dir = TempDir::new().unwrap();
        let hung = hung_reads * RESOLVES_AT_ONCE;
        let last = hung + 1;
        let script = format!(
            r#"#!/bin/sh
case $2 in
    */merge_requests/{last}) ;;
    *) echo $$ >> pids; exec /bin/sleep 120 ;;
esac
echo 'HTTP/1.1 200 OK'
echo
echo '{{"title":"Fix","web_url":"https://gitlab.com/a/b","state":"opened","draft":false,"created_at":"","updated_at":"","author":{{"username":"author"}},"source_branch":"fix","target_branch":"main","user_notes_count":0}}'
"#
        );
        write_program(&dir.path().join("glab"), &script);
        let home = dir.path().to_str().unwrap();
        let environment = [("HOME", home), ("PATH", home)]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let login = Arc::new(UserLogin::given(environment));
        let forges = Arc::new(ForgeRegistry::for_daemon(login));
        let mut reader = Reader::new(&forges, &Arc::default(), "gitlab.com");
        let pr = |number: usize| PrId {
            repo: RepoId::nested("gitlab.com".into(), "a/b").unwrap(),
            number: number.try_into().unwrap(),
        };
        let plan = FetchPlan {
            links: (1..=last).map(pr).collect(),
            ..FetchPlan::default()
        };
        let mut reads = Reads::default();
        let pids = || -> Vec<i32> {
            let pids = std::fs::read_to_string(dir.path().join("pids")).unwrap_or_default();
            pids.lines().map(|pid| pid.parse().unwrap()).collect()
        };
        let expire = async {
            for read in 1..=hung_reads {
                while pids().len() < read * RESOLVES_AT_ONCE {
                    tokio::task::yield_now().await;
                }
                tokio::time::pause();
                tokio::time::advance(DEADLINE).await;
                tokio::time::resume();
            }
        };

        tokio::join!(read_into(&mut reader, plan, 0, &mut reads), expire);

        let is_read = |number| matches!(reads.prs[&pr(number)], Read::Summary(_));
        let read: Vec<usize> = (1..=last).filter(|number| is_read(*number)).collect();
        let expected = if answered { vec![last] } else { vec![] };
        assert_eq!((read, reads.prs.len()), (expected, last));
        while pids().iter().any(|pid| process_is_running(*pid)) {
            tokio::task::yield_now().await;
        }
    }
}
