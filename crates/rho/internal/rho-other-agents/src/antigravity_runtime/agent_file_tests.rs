use pretty_assertions::assert_eq;

use super::*;

// Covers: the run writes the exact agy agent file at the path agy discovers
// (`<root>/.agents/agents/<name>.md`) with the kept tools as its allowlist,
// and the MCP servers the agent may use, none listed when it gets none,
// under a name no other run (or project) shares. Kills: rho's server left
// out of `mcpServers:`, or listed as a plain name (agy rejects the file and
// runs its default agent), or the person's own servers inherited
// (`inheritMcp` left out).
// Owner: Antigravity agent file; an offline run of the real agy proves agy takes it.
#[test]
fn writes_the_allowlist_where_agy_discovers_agents() {
    let run_dir = tempfile::tempdir().unwrap();
    let tools = [AntigravityTool::ReadFile, AntigravityTool::RunCommand];
    let mut written = Vec::new();
    for servers in [&[][..], &["rho"]] {
        let agent = write(run_dir.path(), &tools, servers).unwrap();
        let file = agent.root.join(format!(".agents/agents/{}.md", agent.name));
        let text = std::fs::read_to_string(file).unwrap();
        written.push((agent.root, text.replace(&agent.name, "<name>")));
    }
    let root = run_dir.path().join("agy");
    assert_eq!(
        written,
        vec![
            (
                root.clone(),
                "---\nname: <name>\ndescription: Rho delegated run.\ninheritMcp: false\ntools:\n  - read_file\n  - run_command\n---\n".to_owned()
            ),
            (
                root,
                "---\nname: <name>\ndescription: Rho delegated run.\ninheritMcp: false\ntools:\n  - read_file\n  - run_command\nmcpServers:\n  - name: rho\n---\n".to_owned()
            ),
        ]
    );
    let first = write(run_dir.path(), &tools, &[]).unwrap().name;
    assert_ne!(write(run_dir.path(), &tools, &[]).unwrap().name, first);
}
