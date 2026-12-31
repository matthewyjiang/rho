use pretty_assertions::assert_eq;
use rho_protocol::{SessionMcpMode, SessionMcpServer, SessionMcpStatus};

use super::*;

// Covers: a mark changes only the marks of the entry it is saved to, whose
// other keys stay. An unused list goes, since older versions of Rho start no
// server that has one.
// Owner: MCP marks
#[test]
fn a_mark_changes_only_the_list_of_marks() {
    let tools = |names: &[&str], only_read| McpMark::Tools {
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        only_read,
    };
    let cases = [
        (
            "the first mark",
            json!({"command": "c"}),
            tools(&["a", "b"], true),
            Some(json!({"command": "c", "tools": {"read_only": ["a", "b"]}})),
        ),
        (
            "a mark beside others",
            json!({"tools": {"deny": ["x"], "read_only": ["gone", "a"]}}),
            tools(&["a", "b"], true),
            Some(json!({"tools": {"deny": ["x"], "read_only": ["gone", "a", "b"]}})),
        ),
        (
            "the last mark goes, the filter stays",
            json!({"tools": {"deny": ["x"], "read_only": ["a"]}}),
            tools(&["a"], false),
            Some(json!({"tools": {"deny": ["x"]}})),
        ),
        (
            "the last mark goes with its table",
            json!({"command": "c", "tools": {"read_only": ["a"]}}),
            tools(&["a"], false),
            Some(json!({"command": "c"})),
        ),
        (
            "the whole server replaces names",
            json!({"tools": {"read_only": ["a"]}}),
            McpMark::WholeServer(true),
            Some(json!({"tools": {"read_only": ["*"]}})),
        ),
        (
            "the whole server off leaves none",
            json!({"command": "c", "tools": {"read_only": ["*", "a"]}}),
            McpMark::WholeServer(false),
            Some(json!({"command": "c"})),
        ),
        (
            "a stale whole-server switch leaves individual marks alone",
            json!({"tools": {"read_only": ["a", "b"]}}),
            McpMark::WholeServer(false),
            Some(json!({"tools": {"read_only": ["a", "b"]}})),
        ),
        (
            "a tool of a server marked whole meanwhile",
            json!({"tools": {"read_only": ["*"]}}),
            tools(&["a"], true),
            Some(json!({"tools": {"read_only": ["*"]}})),
        ),
        (
            "a tool named like the whole server",
            json!({"command": "c"}),
            tools(&["*"], true),
            Some(json!({"command": "c"})),
        ),
        (
            "an entry Rho can't have started",
            json!({"tools": "all"}),
            McpMark::WholeServer(true),
            None,
        ),
    ];
    for (name, entry, mark, expected) in cases {
        assert_eq!(mark.apply(entry), expected, "{name}");
    }
}

fn server(tools: Vec<McpToolInfo>, whole: bool) -> McpServers {
    let server = SessionMcpServer {
        identity: "tracker".into(),
        enabled: true,
        status: SessionMcpStatus::Connected,
        tool_count: tools.len() as u64,
        detail: String::new(),
        error: None,
    };
    let answer = SessionMcpServerAnswer::from(server).with_tools(tools);
    McpServers {
        inventory: SessionMcpInventoryAnswer::new(
            "config.toml".into(),
            SessionMcpMode::Native,
            vec![answer],
            /*tool_sources_loading*/ false,
        ),
        marked_whole: whole.then(|| "tracker".to_owned()).into_iter().collect(),
    }
}

// Covers: `/mcp` offers the server's own hints only while nothing is marked,
// marks nothing without a choice, and changes no single tool while the whole
// server is marked, or where the marks aren't the user's.
// Owner: MCP marks
#[test]
fn a_server_page_asks_once_and_changes_only_what_is_chosen() {
    let tool = |name: &str, marked, hint| McpToolInfo::new(name, marked, hint);
    let mark = |name: &str, only_read| {
        ServerChoice::Mark(McpMark::Tools {
            names: vec![name.to_owned()],
            only_read,
        })
    };
    let unmarked = vec![
        tool("search", Some(false), Some(true)),
        tool("write", Some(false), Some(false)),
        tool("list", Some(false), None),
    ];
    let mut one_marked = unmarked.clone();
    one_marked[0].read_only = Some(true);
    let all_marked = ["search", "write"]
        .map(|name| tool(name, Some(true), Some(true)))
        .to_vec();
    let star = tool(WHOLE_SERVER, Some(false), Some(true));
    use ServerView::{Question, Tools, Unmarkable};
    let cases = [
        (
            "hints",
            unmarked.clone(),
            false,
            Question,
            TAKE_HINTS,
            mark("search", true),
        ),
        (
            "choose myself",
            unmarked.clone(),
            false,
            Question,
            "",
            ServerChoice::ShowTools,
        ),
        (
            "no hints",
            vec![unmarked[2].clone()],
            false,
            Tools,
            "tool:list",
            mark("list", true),
        ),
        (
            "a marked tool",
            one_marked,
            false,
            Tools,
            "tool:search",
            mark("search", false),
        ),
        (
            "each tool marked is not the whole server",
            all_marked.clone(),
            false,
            Tools,
            WHOLE_SERVER_ROW,
            ServerChoice::Mark(McpMark::WholeServer(true)),
        ),
        (
            "the whole server off",
            all_marked.clone(),
            true,
            Tools,
            WHOLE_SERVER_ROW,
            ServerChoice::Mark(McpMark::WholeServer(false)),
        ),
        (
            "one of a whole server",
            all_marked,
            true,
            Tools,
            "tool:write",
            ServerChoice::WholeServerIsOn,
        ),
        (
            "hints beside a tool named like the whole server",
            vec![star.clone(), unmarked[0].clone()],
            false,
            Question,
            TAKE_HINTS,
            mark("search", true),
        ),
        (
            "a tool named like the whole server",
            vec![star],
            false,
            Tools,
            "tool:*",
            ServerChoice::OnlyWithServer,
        ),
        (
            "a plugin's",
            vec![tool("search", None, Some(true))],
            false,
            Unmarkable,
            "",
            ServerChoice::Back,
        ),
    ];
    for (name, tools, whole, view, row, expected) in cases {
        let servers = server(tools, whole);
        let page = servers.page_of("tracker", /*shown*/ None).expect(name);
        assert_eq!(
            (page.view, servers.choose(&page, row)),
            (view, expected),
            "{name}"
        );
    }
}

// Covers: servers read again while a page is open never bring the question
// back over the tools, nor leave a question or tools that no longer apply.
// Owner: MCP marks
#[test]
fn a_page_read_again_shows_what_still_applies() {
    use ServerView::{Question, Tools, Unmarkable};
    let view = |shown, marked| {
        let tools = vec![McpToolInfo::new("search", marked, Some(true))];
        let page = server(tools, /*whole*/ false).page_of("tracker", Some(shown));
        page.map(|page| page.view)
    };
    let cases = [
        (Question, Some(false), Question),
        (Question, Some(true), Tools),
        (Question, None, Unmarkable),
        (Tools, Some(false), Tools),
        (Tools, None, Unmarkable),
        (Unmarkable, Some(true), Tools),
    ];
    for (shown, marked, expected) in cases {
        assert_eq!(view(shown, marked), Some(expected), "{shown:?} {marked:?}");
    }
}

// Covers: the page shows a mark at once, so a second key takes it back
// rather than setting it again, and one after the whole server is marked
// changes no single tool.
// Owner: MCP marks
#[test]
fn the_next_key_builds_on_the_mark_before_its_save() {
    let tools = ["search", "write"]
        .map(|name| McpToolInfo::new(name, Some(false), None))
        .to_vec();
    let servers = server(tools, /*whole*/ false);
    let page = servers.page_of("tracker", Some(ServerView::Tools)).unwrap();
    let second = |first: &str, second: &str| {
        let ServerChoice::Mark(mark) = servers.choose(&page, first) else {
            panic!("{first} marks nothing");
        };
        servers.with_mark("tracker", &mark).choose(&page, second)
    };
    assert_eq!(
        [
            second("tool:search", "tool:search"),
            second(WHOLE_SERVER_ROW, "tool:search"),
            second(WHOLE_SERVER_ROW, WHOLE_SERVER_ROW),
        ],
        [
            ServerChoice::Mark(McpMark::Tools {
                names: vec!["search".to_owned()],
                only_read: false,
            }),
            ServerChoice::WholeServerIsOn,
            ServerChoice::Mark(McpMark::WholeServer(false)),
        ]
    );
}
