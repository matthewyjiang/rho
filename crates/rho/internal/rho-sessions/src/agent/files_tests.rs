use pretty_assertions::assert_eq;

use super::UserAgentFile;
use crate::agent::{AgentCatalog, AgentOrigin};

// Covers: only the user's own agents (`~/.rho/agents`, project) name a
// file to save or delete; shared, built-in, and internal agents never do.
// Owner: agent files
#[test]
fn only_user_agents_name_an_editable_file() {
    let home = tempfile::tempdir().expect("home");
    let cwd = tempfile::tempdir().expect("cwd");
    let agent = "---\ndescription: d\n---\nbody\n";
    for (dir, id) in [
        (home.path().join(".rho/agents"), "mine"),
        (home.path().join(".agents/agents"), "shared"),
        (cwd.path().join(".agents/agents"), "project"),
    ] {
        std::fs::create_dir_all(&dir).expect("agents dir");
        std::fs::write(dir.join(format!("{id}.md")), agent).expect("write agent");
    }
    let catalog = AgentCatalog::discover_with_home(cwd.path(), Some(home.path())).expect("catalog");

    let origins = ["mine", "project", "shared", "reviewer", "session-title"].map(|id| {
        UserAgentFile::find(&catalog, id)
            .ok()
            .map(|target| target.origin)
    });

    assert_eq!(
        origins,
        [
            Some(AgentOrigin::RhoHome),
            Some(AgentOrigin::Project),
            None,
            None,
            None,
        ]
    );
}
