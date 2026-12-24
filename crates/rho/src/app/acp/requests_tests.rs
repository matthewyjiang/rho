use std::{collections::BTreeSet, path::PathBuf};

use agent_client_protocol::v1::schema::{
    AudioContent, BlobResourceContents, ContentBlock as AcpContentBlock, EmbeddedResource,
    EmbeddedResourceResource, EnvVariable, ImageContent, McpServer as AcpMcpServer, McpServerHttp,
    McpServerStdio, ResourceLink, TextContent, TextResourceContents,
};
use pretty_assertions::assert_eq;
use rho_protocol::{
    ChildThreads, ContentBlock, DetailedSessionSummary, McpServer, SessionId,
    SessionListDetailedResponse, SessionListResponse, SessionPart, SessionSetup, SessionSummary,
};
use serde_json::json;

use super::{prompt_content, root_session_list, session_list, Launch, LaunchHost};
use crate::app::{
    acp::host_features::{FormDialect, Forms, HostFeatures},
    prompt_content::fence_context,
};

// Covers: each ACP prompt block reaches the daemon as the wire block of its
// kind, and blocks the wire has no kind for as fenced text the model still
// sees
// Owner: ACP request mapping
#[test]
fn prompt_blocks_become_wire_content() {
    let blob = BlobResourceContents::new("AAAA", "file:///logo.png").mime_type("image/png");
    let cases = [
        (
            AcpContentBlock::Text(TextContent::new("hello")),
            ContentBlock::Text {
                text: "hello".into(),
            },
        ),
        (
            AcpContentBlock::Image(ImageContent::new("iVBOR", "image/png")),
            ContentBlock::Image {
                mime_type: "image/png".into(),
                data: "iVBOR".into(),
            },
        ),
        (
            AcpContentBlock::ResourceLink(
                ResourceLink::new("notes", "file:///notes.md").description("Meeting notes"),
            ),
            ContentBlock::ResourceLink {
                uri: "file:///notes.md".into(),
                name: "notes".into(),
                description: Some("Meeting notes".into()),
            },
        ),
        (
            AcpContentBlock::Resource(EmbeddedResource::new(
                EmbeddedResourceResource::TextResourceContents(TextResourceContents::new(
                    "fn main() {}",
                    "file:///main.rs",
                )),
            )),
            ContentBlock::Resource {
                uri: "file:///main.rs".into(),
                text: "fn main() {}".into(),
            },
        ),
        (
            AcpContentBlock::Resource(EmbeddedResource::new(
                EmbeddedResourceResource::BlobResourceContents(blob),
            )),
            ContentBlock::Text {
                text: fence_context("resource", "file:///logo.png image/png", "AAAA"),
            },
        ),
        (
            AcpContentBlock::Audio(AudioContent::new("UklGR", "audio/wav")),
            ContentBlock::Text {
                text: fence_context("audio", "audio/wav", "UklGR"),
            },
        ),
    ];
    for (block, expected) in cases {
        assert_eq!(
            prompt_content(std::slice::from_ref(&block)),
            [expected],
            "{block:?}"
        );
    }
}

// Covers: every session gets the launch flags' directories, parts, and
// `--t3code` host child threads, the host's directories after them without
// repeats, its MCP servers but those Rho cannot speak, and no questionnaire
// when the host draws no forms
// Owner: ACP request mapping
#[test]
fn launch_flags_and_host_request_make_the_session_setup() {
    let launch = Launch {
        agent: Some("reviewer".into()),
        added_dirs: vec![PathBuf::from("/shared")],
        without: BTreeSet::from([SessionPart::Tools]),
        host: LaunchHost::T3Code,
    };
    let servers = [
        AcpMcpServer::Stdio(
            McpServerStdio::new("files", "/bin/files")
                .args(vec!["--root".into()])
                .env(vec![
                    EnvVariable::new("TOKEN", "old"),
                    EnvVariable::new("TOKEN", "new"),
                ]),
        ),
        AcpMcpServer::Http(McpServerHttp::new("search", "https://search.example")),
    ];
    let directories = [PathBuf::from("/shared"), PathBuf::from("/docs")];

    let with_forms = launch.setup(
        &directories,
        &servers,
        /*system_prompt*/ None,
        HostFeatures {
            forms: Forms::Available(FormDialect::Standard),
            ..HostFeatures::default()
        },
    );
    let without_forms = launch.setup(
        &[],
        &[],
        /*system_prompt*/ None,
        HostFeatures::default(),
    );

    assert_eq!(
        with_forms,
        SessionSetup {
            additional_directories: vec![PathBuf::from("/shared"), PathBuf::from("/docs")],
            mcp_servers: vec![
                McpServer::Stdio {
                    name: "files".into(),
                    command: "/bin/files".into(),
                    args: vec!["--root".into()],
                    env: [("TOKEN".to_owned(), "new".to_owned())]
                        .into_iter()
                        .collect(),
                },
                McpServer::Http {
                    name: "search".into(),
                    url: "https://search.example".into(),
                    headers: [].into_iter().collect(),
                },
            ],
            without: BTreeSet::from([SessionPart::Tools]),
            child_threads: ChildThreads::Host,
            idle_wake: rho_protocol::IdleWake::Never,
            sign_in: rho_protocol::SignIn::Required,
            surfaces: rho_protocol::Surfaces::Unsupported,
            surface_components: Default::default(),
            secret_asks: rho_protocol::SecretAsks::Unsupported,
            session_secret_asks: rho_protocol::SecretAsks::Unsupported,
            system_prompt: None,
            model: None,
        }
    );
    assert_eq!(
        (without_forms.without, without_forms.child_threads),
        (
            BTreeSet::from([SessionPart::Tools, SessionPart::Questions]),
            ChildThreads::Host,
        )
    );
}

// Covers: a listed session is labelled with its title, else its first user
// message, with its last save in RFC 3339, and the next page's cursor
// Owner: ACP request mapping
#[test]
fn listed_sessions_carry_label_time_and_cursor() {
    let summary = |id: &str, title: Option<&str>| SessionSummary {
        session: SessionId::new(id),
        cwd: "/work".into(),
        added_dirs: vec!["/docs".into()],
        title: title.map(str::to_owned),
        first_user_message: Some("fix the build".into()),
        last_user_message: None,
        updated_at: 1_700_000_000,
    };
    let listed = session_list(SessionListResponse {
        sessions: vec![summary("a", Some("Build fix")), summary("b", None)],
        next_cursor: Some("page-2".into()),
    });

    assert_eq!(
        serde_json::to_value(listed).unwrap(),
        json!({
            "sessions": [
                {
                    "sessionId": "a",
                    "cwd": "/work",
                    "additionalDirectories": ["/docs"],
                    "title": "Build fix",
                    "updatedAt": "2023-11-14T22:13:20Z",
                },
                {
                    "sessionId": "b",
                    "cwd": "/work",
                    "additionalDirectories": ["/docs"],
                    "title": "fix the build",
                    "updatedAt": "2023-11-14T22:13:20Z",
                },
            ],
            "nextCursor": "page-2",
        })
    );
}

// Covers: ACP v2's list leaves out a session another session started while
// the parent is on the same page, as the parent's resume announces it as a
// child, and keeps one whose parent is not, which nothing else would show;
// the next page's cursor is kept.
// Owner: ACP v2 session list
#[test]
fn v2_list_leaves_out_children_of_listed_sessions() {
    let row = |id: &str, parent: Option<&str>| {
        let summary = SessionSummary {
            session: SessionId::new(id),
            cwd: "/work".into(),
            added_dirs: Vec::new(),
            title: Some(id.to_owned()),
            first_user_message: None,
            last_user_message: None,
            updated_at: 0,
        };
        DetailedSessionSummary::new(summary, None, parent.map(SessionId::new), None)
    };
    let listed = root_session_list(SessionListDetailedResponse::new(
        vec![
            row("parent", None),
            row("child", Some("parent")),
            row("orphan", Some("deleted")),
        ],
        Some("page-2".into()),
    ));
    let ids: Vec<String> = listed
        .sessions
        .iter()
        .map(|session| session.session_id.0.to_string())
        .collect();

    assert_eq!(
        (ids, listed.next_cursor),
        (
            vec!["parent".to_owned(), "orphan".to_owned()],
            Some("page-2".to_owned())
        )
    );
}
