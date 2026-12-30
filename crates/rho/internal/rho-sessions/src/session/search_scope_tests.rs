use std::{
    fs,
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;
use rho_providers::model::{Message, ModelIdentity};
use rho_sdk::{CancellationToken, CompactionState, Revision, SessionId, SessionSnapshot};
use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;
use crate::{
    added_dirs::METADATA_KEY,
    app::row_locations,
    session::{search, Session, SessionOrigin, SessionProvenance, SessionTarget},
};

/// A session root, and folders whose sessions all say the same word.
struct Machine {
    root: TempDir,
    folders: TempDir,
}

impl Machine {
    /// Repositories `alpha`, with a linked worktree `alpha-wt`, `beta` and
    /// `gamma`, each with one session named after its folder.
    fn new() -> Self {
        let machine = Self {
            root: TempDir::new().unwrap(),
            folders: TempDir::new().unwrap(),
        };
        for repo in ["alpha", "beta", "gamma"] {
            fs::create_dir_all(machine.folder(repo).join(".git")).unwrap();
        }
        let admin = machine.folder("alpha").join(".git/worktrees/alpha-wt");
        fs::create_dir_all(&admin).unwrap();
        fs::write(admin.join("commondir"), "../..").unwrap();
        fs::write(
            machine.folder("alpha-wt").join(".git"),
            format!("gitdir: {}", admin.display()),
        )
        .unwrap();
        for folder in ["alpha", "alpha-wt", "beta", "gamma"] {
            machine
                .session(folder, folder, /*started_by*/ None)
                .append_message(&Message::user_text("scopeword"))
                .unwrap();
        }
        machine
    }

    /// The folder `name`, made if it isn't there.
    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.folders.path().canonicalize().unwrap().join(name);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn session(&self, id: &str, folder: &str, started_by: Option<&str>) -> Session {
        let provenance = SessionProvenance {
            started_by: started_by.map(str::to_owned),
            ..SessionOrigin::Daemon.into()
        };
        let cwd = self.folder(folder);
        Session::create_with_id_in_root(self.root.path(), &cwd, id, /*agent*/ None, provenance)
            .unwrap()
    }

    fn call(&self, caller: Caller<'_>, args: Value) -> anyhow::Result<Value> {
        let output = search::execute(
            self.root.path(),
            caller,
            serde_json::from_value(args)?,
            rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
            row_locations,
            &CancellationToken::new(),
        )?;
        Ok(serde_json::from_str(&output)?)
    }

    /// The sessions `caller`'s default search finds, each of which must
    /// open with a default read, and the folders an empty search names.
    fn reach(&self, caller: Caller<'_>) -> (Vec<String>, Vec<String>) {
        let found = self
            .call(caller, json!({"action":"search","query":"scopeword"}))
            .unwrap();
        assert_eq!(
            found.get("searched").is_none(),
            found["total_sessions"] != 0
        );
        let mut ids = Vec::new();
        for group in found["sessions"].as_array().unwrap() {
            let read = json!({"action":"read","session":group["session"],
                "anchor":group["excerpts"][0]["anchor"]});
            assert_eq!(self.call(caller, read).unwrap()["text"], "scopeword");
            ids.push(group["id"].as_str().unwrap().to_owned());
        }
        ids.sort();
        let empty = self
            .call(caller, json!({"action":"search","query":"neversaid"}))
            .unwrap();
        let searched = empty["searched"].as_array().unwrap().iter();
        let searched = searched
            .map(|folder| {
                let name = Path::new(folder.as_str().unwrap()).file_name().unwrap();
                name.to_str().unwrap().to_owned()
            })
            .collect();
        (ids, searched)
    }
}

// Covers: the default scope of a session outside every repository found
// nothing, which reads as "never discussed". It must cover the repositories
// of the session's additional directories with their worktrees, else those
// of the nearest starter that has one, for reads too, never another
// repository's, and end where the starters do or run in a circle.
// Owner: session search scope.
#[test]
fn repo_scope_covers_the_repositories_a_session_works_in() {
    let machine = Machine::new();
    let lead = machine.session("lead", "leads/one", /*started_by*/ None);
    let dirs = ["alpha", "beta"].map(|name| machine.folder(name));
    let history = vec![Message::user_text("plan")];
    let snapshot = SessionSnapshot::new(
        SessionId::from_string(lead.id().to_owned()).unwrap(),
        Revision::from_u64(1),
        history.clone(),
        ModelIdentity::new("provider", "api", "model"),
        CompactionState::default(),
    )
    .with_metadata(METADATA_KEY, serde_json::to_string(&dirs).unwrap());
    lead.save_snapshot(&snapshot, &history).unwrap();
    machine.session("orchestrator", "leads/one/job", Some("lead"));
    machine.session("helper", "leads/one/job", Some("orchestrator"));
    let owner = SessionTarget::new("orchestrator", machine.folder("leads/one/job"));
    let subagent = SessionProvenance {
        parent: Some(owner.clone()),
        ..SessionOrigin::Subagent.into()
    };
    let root = machine.root.path();
    Session::create_with_id_in_root(root, &owner.cwd, "subagent", /*agent*/ None, subagent)
        .unwrap();
    machine.session("orphan", "leads/one/job", Some("deleted"));
    machine.session("ping", "leads/one/job", Some("pong"));
    machine.session("pong", "leads/one/job", Some("ping"));
    machine.session("worker", "gamma", Some("lead"));

    let gone = machine.folders.path().join("gone");
    let of_lead = (
        vec!["alpha", "alpha-wt", "beta"],
        vec!["job", "alpha", "beta"],
    );
    let nothing = (vec![], vec!["job"]);
    let cases = [
        ("orchestrator", "leads/one/job", vec![], of_lead.clone()),
        ("helper", "leads/one/job", vec![], of_lead.clone()),
        ("subagent", "leads/one/job", vec![], of_lead.clone()),
        ("orphan", "leads/one/job", vec![], nothing.clone()),
        ("ping", "leads/one/job", vec![], nothing),
        // Its own directories go before its starter's.
        (
            "orchestrator",
            "leads/one/job",
            vec![
                machine.folder("alpha-wt"),
                machine.folder("plain"),
                gone.clone(),
            ],
            (vec!["alpha", "alpha-wt"], vec!["job", "alpha"]),
        ),
        // Directories in no repository don't count as its own.
        (
            "orchestrator",
            "leads/one/job",
            vec![machine.folder("plain"), gone],
            of_lead,
        ),
        // The repository it is in goes before its starter's too.
        ("worker", "gamma", vec![], (vec!["gamma"], vec!["gamma"])),
        (
            "worker",
            "gamma",
            vec![machine.folder("beta")],
            (vec!["beta", "gamma"], vec!["gamma", "beta"]),
        ),
    ];
    for (id, folder, added_dirs, (found, searched)) in cases {
        let caller = Caller {
            id,
            cwd: &machine.folder(folder),
            added_dirs: &added_dirs,
            bot_chat: None,
        };
        let owned = |names: Vec<&str>| names.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(
            machine.reach(caller),
            (owned(found), owned(searched)),
            "{id} with {added_dirs:?}"
        );
    }
}
