use super::super::{
    handoff_test_support::sessions_in,
    test_sessions::{load, Load},
};
use super::*;
use tempfile::TempDir;

// Covers: a request authenticated before revoke or suspend cannot start a turn afterwards.
// Owner: guest admission, under the loaded session's turn lock.
#[tokio::test]
async fn guest_admission_rechecks_the_grant_and_loaded_session() {
    let home = TempDir::new().unwrap();
    let root = TempDir::new().unwrap();
    let sessions = sessions_in(&home);
    let session = load(&sessions, &root, Load::Saved).await;
    let mut grant = Grant {
        info: GuestGrant {
            id: "test".to_owned(),
            session: rho_protocol::SessionId::new(session.id.to_string()),
            origin: "https://guest.example".into(),
            access: GuestAccess::Prompt,
            expires_at: 0,
        },
        sessions: Arc::downgrade(&sessions),
        session: Arc::downgrade(&session),
        device: None,
        end: CancellationToken::new(),
        expires: SystemTime::now() + LIFETIME,
        deadline: Instant::now() + LIFETIME,
    };
    let held = session.engine.lock().await;
    assert!(matches!(
        grant.prompt("busy").await,
        Err(server::Denied::Busy)
    ));
    drop(held);
    grant.expires = SystemTime::now();
    assert!(matches!(
        grant.prompt("suspended").await,
        Err(server::Denied::Closed)
    ));
    grant.expires = SystemTime::now() + LIFETIME;
    grant.end.cancel();
    assert!(matches!(
        grant.prompt("revoked").await,
        Err(server::Denied::Closed)
    ));
    grant.end = CancellationToken::new();
    {
        let mut turn = session.turn();
        assert!(sessions.evict(&mut [(&session.id, &session, &mut turn)]));
    }
    assert!(matches!(
        grant.prompt("unloaded").await,
        Err(server::Denied::Closed)
    ));
}
