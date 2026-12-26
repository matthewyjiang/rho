use super::*;
use pretty_assertions::assert_eq;

// Covers: waiting for a slot consumes the same deadline as a running lookup.
// Owner: GitLab batch reads
#[tokio::test(start_paused = true)]
async fn queued_work_expires_without_starting_another_process() {
    let budget = Budget {
        slots: tokio::sync::Semaphore::new(1),
        end: Instant::now() + DEADLINE,
    };
    let (hung, queued) = tokio::join!(
        biased;
        budget.run::<()>(std::future::pending()),
        budget.run(async { Ok(()) }),
    );
    assert_eq!((hung, queued), (Err(timed_out()), Err(timed_out())));
}

#[cfg(unix)]
mod processes {
    use super::*;
    use crate::executable::write_program;
    use pretty_assertions::assert_eq;
    use tempfile::TempDir;

    fn glab(dir: &TempDir, user: &str) -> GitLab {
        let script = r#"#!/bin/sh
case $2 in
    user) echo user >> viewers; USER_RESPONSE ;;
    */merge_requests/1) : > slow; exec /bin/sleep 120 ;;
    */merge_requests/*)
        echo 'HTTP/1.1 200 OK'
        echo
        echo '{"title":"Fix","web_url":"https://gitlab.com/a/b","state":"opened","draft":false,"created_at":"","updated_at":"","author":{"username":"author"},"source_branch":"fix","target_branch":"main","user_notes_count":0}' ;;
    *) exit 1 ;;
esac
"#;
        write_program(
            &dir.path().join("glab"),
            &script.replace("USER_RESPONSE", user),
        );
        let home = dir.path().to_str().unwrap();
        GitLab::new(
            [
                ("HOME".into(), home.to_owned()),
                ("PATH".into(), home.to_owned()),
            ]
            .into_iter()
            .collect(),
        )
        .unwrap()
    }

    fn pr(number: u32) -> PrId {
        PrId {
            repo: RepoId::nested("gitlab.com".into(), "a/b").unwrap(),
            number,
        }
    }

    // Covers: a hung MR or viewer must not erase a completed summary.
    // Owner: GitLab batch reads
    #[tokio::test]
    async fn deadline_preserves_other_links_and_fails_unfinished_reads() {
        let dir = TempDir::new().unwrap();
        let api = glab(&dir, "exec /bin/sleep 120");
        let plan = FetchPlan {
            links: vec![pr(1), pr(2)],
            details: vec![pr(2)],
            ..FetchPlan::default()
        };
        // Starting the viewer proves the second MR answered despite the hung first one.
        let expire = async {
            while !dir.path().join("slow").exists() || !dir.path().join("viewers").exists() {
                tokio::task::yield_now().await;
            }
        };
        let result = read(&api, &plan);
        tokio::pin!(result);
        tokio::select! {
            _ = expire => (),
            answer = &mut result => panic!("batch ended before both requests started: {answer:?}"),
        }
        tokio::time::pause();
        tokio::time::advance(DEADLINE).await;
        let batch = result.await.unwrap();
        assert!(matches!(&batch.links[..], [(id, Found::Pr(_))] if *id == pr(2)));
        assert_eq!(batch.failed_prs, [(pr(1), timed_out())]);
        let detail = batch.details[0].1.as_ref().unwrap();
        assert_eq!(detail.viewer, Viewer::Unavailable);
    }

    // Covers: watches need the signed-in viewer, not the author, on each MR.
    // Owner: GitLab batch reads
    #[tokio::test]
    async fn details_share_the_current_account() {
        let dir = TempDir::new().unwrap();
        let api = glab(
            &dir,
            r#"printf 'HTTP/1.1 200 OK\n\n{"username":"reviewer"}\n'"#,
        );
        let plan = FetchPlan {
            details: vec![pr(2), pr(3)],
            ..FetchPlan::default()
        };
        let batch = read(&api, &plan).await.unwrap();
        let viewers: Vec<_> = batch
            .details
            .iter()
            .map(|(_, detail)| detail.as_ref().unwrap().viewer.login())
            .collect();
        assert_eq!(viewers, [Some("reviewer"), Some("reviewer")]);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("viewers")).unwrap(),
            "user\n"
        );
    }
}
