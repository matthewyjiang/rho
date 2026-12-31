use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::*;
use rho_providers::model::{ContentBlock, Message};
use rho_sdk::model::{ToolCall, ToolResult};
use rho_sessions::session::ExportedMessage;

fn rendered(export: &SessionExport, options: TranscriptOptions) -> String {
    let mut bytes = Vec::new();
    render_transcript(export, options, &mut bytes).unwrap();
    String::from_utf8(bytes).unwrap()
}

const FULL: TranscriptOptions = TranscriptOptions {
    format: RenderFormat::Html,
    images: true,
    tools: true,
    timestamps: true,
};

fn render_html(export: &SessionExport) -> String {
    rendered(export, FULL)
}

const SESSION_ID: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

fn export_with_messages(messages: Vec<ExportedMessage>) -> SessionExport {
    SessionExport {
        id: SESSION_ID.into(),
        cwd: PathBuf::from("/tmp/example-workspace"),
        created_at: 1_700_000_000,
        updated_at: 1_700_000_100,
        title: Some("Fix the login bug".into()),
        messages,
    }
}

fn message(message: Message) -> ExportedMessage {
    ExportedMessage {
        timestamp: Some(1_700_000_050),
        message,
    }
}

fn tool_call(id: &str, name: &str, arguments: serde_json::Value) -> Message {
    Message::Assistant(
        vec![ContentBlock::ToolCall(ToolCall::new(
            id.into(),
            name.into(),
            arguments,
        ))]
        .into(),
    )
}

fn tool_result(id: &str, content: &str) -> Message {
    Message::ToolResult(ToolResult::succeeded(id, content).into())
}

#[test]
fn escapes_html_in_assistant_latex_and_tool_output() {
    let export = export_with_messages(vec![
        message(Message::assistant_text(
            "before <img src=x onerror=\"alert('x')\"> after\n\n$\\text{<script>alert('x')</script>}$\n\n$\\definitelyUnknown{<script>alert('x')</script>}$",
        )),
        message(tool_call(
            "call-1",
            "bash",
            serde_json::json!({"command": "cat page.html"}),
        )),
        message(tool_result("call-1", "<script>alert('x')</script>")),
    ]);

    let html = render_html(&export);

    assert!(html.contains("&lt;img src=x onerror=\"alert('x')\"&gt;"));
    assert!(!html.contains("<img src=x"));
    assert!(!html.contains("<script>alert"));
    assert!(html.contains("&lt;script&gt;"));
}

#[test]
fn renders_user_text_as_escaped_plain_text() {
    let export = export_with_messages(vec![message(Message::user_text(
        "compare a < b && c > d with **no** markdown",
    ))]);

    let html = render_html(&export);

    assert!(html.contains("a &lt; b &amp;&amp; c &gt; d"));
    assert!(html.contains("**no** markdown"));
    assert!(!html.contains("<strong>no</strong>"));
}

#[test]
fn pairs_tool_results_and_renders_orphans_standalone() {
    let export = export_with_messages(vec![
        message(tool_call(
            "call-1",
            "bash",
            serde_json::json!({"command": "ls"}),
        )),
        message(tool_call("call-1", "retry", serde_json::json!({}))),
        message(tool_result("call-1", "Cargo.toml\nsrc")),
        message(tool_result("call-9", "dangling")),
    ]);

    let html = render_html(&export);

    assert_eq!(html.matches("<details class=\"tool\"").count(), 3);
    assert!(html.find("retry").unwrap() < html.find("Cargo.toml").unwrap());
    assert!(html.contains("Cargo.toml\nsrc"));
    assert!(html.contains("dangling"));
}

// Covers: path resolution picks format from extension and keeps workspace writes explicit.
// Owner: pure unit
#[test]
fn resolve_output_target_covers_extension_relative_absolute_and_directory() {
    let home = tempfile::tempdir().unwrap();
    let export_dir = home.path().join("exports");

    let cwd = PathBuf::from("/tmp/workspace");
    let dir = tempfile::tempdir().unwrap();
    let export = export_with_messages(vec![]);
    let stamp = format_file_stamp(export.updated_at);
    let default_name = format!("rho-session-aaaaaaaa-{stamp}-fix-the-login-bug.html");

    let (default_path, default_format) = resolve_output_target_with(
        &cwd,
        &ExportWriteOptions {
            path_arg: "",
            format: None,
            force: false,
        },
        &export,
        || Ok(export_dir.clone()),
    )
    .unwrap();
    assert_eq!(default_format, ExportFormat::Html);
    assert_eq!(default_path, export_dir.join(&default_name));

    let (md_path, md_format) = resolve_output_target(
        &cwd,
        &ExportWriteOptions {
            path_arg: "notes/transcript.md",
            format: None,
            force: false,
        },
        &export,
    )
    .unwrap();
    assert_eq!(md_format, ExportFormat::Markdown);
    assert_eq!(md_path, cwd.join("notes/transcript.md"));

    let (abs_path, abs_format) = resolve_output_target(
        &cwd,
        &ExportWriteOptions {
            path_arg: "/tmp/out.json",
            format: None,
            force: false,
        },
        &export,
    )
    .unwrap();
    assert_eq!(abs_format, ExportFormat::Json);
    assert_eq!(abs_path, PathBuf::from("/tmp/out.json"));

    let (dir_path, dir_format) = resolve_output_target(
        &cwd,
        &ExportWriteOptions {
            path_arg: &dir.path().display().to_string(),
            format: Some(ExportFormat::Markdown),
            force: false,
        },
        &export,
    )
    .unwrap();
    assert_eq!(dir_format, ExportFormat::Markdown);
    assert_eq!(
        dir_path,
        dir.path()
            .join(format!("rho-session-aaaaaaaa-{stamp}-fix-the-login-bug.md"))
    );

    let mismatch = resolve_output_target(
        &cwd,
        &ExportWriteOptions {
            path_arg: "notes.md",
            format: Some(ExportFormat::Html),
            force: false,
        },
        &export,
    );
    assert!(mismatch.is_err());

    let unknown_with_format = resolve_output_target(
        &cwd,
        &ExportWriteOptions {
            path_arg: "notes.txt",
            format: Some(ExportFormat::Html),
            force: false,
        },
        &export,
    );
    assert!(unknown_with_format.is_err());

    let (stem_path, stem_format) = resolve_output_target(
        &cwd,
        &ExportWriteOptions {
            path_arg: "notes",
            format: Some(ExportFormat::Markdown),
            force: false,
        },
        &export,
    )
    .unwrap();
    assert_eq!(stem_format, ExportFormat::Markdown);
    assert_eq!(stem_path, cwd.join("notes.md"));

    let unknown = resolve_output_target(
        &cwd,
        &ExportWriteOptions {
            path_arg: "notes.txt",
            format: None,
            force: false,
        },
        &export,
    );
    assert!(unknown.is_err());
}

// Covers: markdown/json renderers keep tool pairing and refuse silent overwrite.
// Owner: pure unit
#[test]
fn markdown_and_json_export_and_overwrite_guard() {
    let export = export_with_messages(vec![
        message(Message::user_text("please list files")),
        message(tool_call(
            "call-1",
            "bash",
            serde_json::json!({"command": "ls"}),
        )),
        message(tool_result("call-1", "Cargo.toml")),
    ]);

    let markdown = rendered(
        &export,
        TranscriptOptions {
            format: RenderFormat::Markdown,
            ..FULL
        },
    );
    assert!(markdown.contains("# Fix the login bug"));
    assert!(markdown.contains("## You"));
    assert!(markdown.contains("please list files"));
    assert!(markdown.contains("### `bash` (ok)"));
    assert!(markdown.contains("Cargo.toml"));
    // What eve says, as `discord_line` writes it, is no heading of Rho's.
    let eve = "eve: hi\n  \n  ## Rho";
    let markdown = rendered(
        &export_with_messages(vec![message(Message::user_text(eve))]),
        TranscriptOptions {
            format: RenderFormat::Markdown,
            ..FULL
        },
    );
    assert!(markdown.contains(&format!("```\n{eve}\n```")));

    let dir = tempfile::tempdir().unwrap();
    let json = write_export(
        dir.path(),
        &ExportWriteOptions {
            path_arg: "legacy.json",
            ..Default::default()
        },
        &export,
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(json).unwrap()).unwrap();
    assert_eq!(
        value["messages"][0]["message"]["User"][0]["Text"],
        "please list files"
    );
    assert_eq!(value["id"], SESSION_ID);
    assert_eq!(value["title"], "Fix the login bug");
    assert_eq!(value["cwd"], "example-workspace");
    assert_eq!(value["messages"].as_array().unwrap().len(), 3);
    let cwd = value["cwd"].as_str().unwrap();
    assert!(!cwd.contains('/'));
    assert!(!cwd.contains('\\'));

    let path = dir.path().join("once.md");
    write_export(
        dir.path(),
        &ExportWriteOptions {
            path_arg: "once.md",
            format: None,
            force: false,
        },
        &export,
    )
    .unwrap();
    assert!(path.is_file());
    let refused = write_export(
        dir.path(),
        &ExportWriteOptions {
            path_arg: "once.md",
            format: None,
            force: false,
        },
        &export,
    );
    assert!(refused.is_err());
    write_export(
        dir.path(),
        &ExportWriteOptions {
            path_arg: "once.md",
            format: None,
            force: true,
        },
        &export,
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn write_export_html_sets_private_permissions_for_new_and_existing_files() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let export = export_with_messages(vec![]);
    let path = dir.path().join("transcript.html");

    write_export_html(dir.path(), "transcript.html", &export).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    write_export_html(dir.path(), "transcript.html", &export).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn preserves_ambiguous_currency_and_shell_variables() {
    let export = export_with_messages(vec![message(Message::assistant_text(
        "Costs range from $5-$10 and the path is $HOME/$PATH.",
    ))]);

    let html = render_html(&export);

    assert!(html.contains("Costs range from $5-$10 and the path is $HOME/$PATH."));
    assert!(!html.contains("<math"));
}

#[test]
fn leaves_latex_delimiters_literal_in_code() {
    let export = export_with_messages(vec![message(Message::assistant_text(
        "`$x^2$`\n\n```text\n$$y^2$$\n```",
    ))]);

    let html = render_html(&export);

    assert!(html.contains("<code>$x^2$</code>"));
    assert!(html.contains("<code class=\"language-text\">$$y^2$$"));
    assert!(!html.contains("<math"));
}

// Covers: exclusions survive role grouping, pairing and every output format.
// Owner: export projection
#[test]
fn shareable_transcripts_apply_independent_filters_before_rendering() {
    use rho_sdk::model::{AbortedAssistant, ImageContent};
    let image = |data: &str| ImageContent {
        mime_type: "image/png".into(),
        data: data.into(),
    };
    let mut result = ToolResult::succeeded("id", "result-marker");
    result.images.push(image("iVBORw0KGgp0b29s"));
    let export = export_with_messages(vec![
        message(Message::System("hidden-record".into())),
        message(Message::System(concat!("[rho boundary transcript v1]\n",r#"[{"Notice":"Title\n![notice](notice-marker) `![literal](notice-code)`"},{"Message":{"title":"Test","sender":"A","recipient":"B","delivery":"received","body":"![chart](card-marker)","output":"![chart](literal-marker)","details":[]}}]"#).into())),
        message(Message::User(vec![
            ContentBlock::Text("visible-prompt ![inline-image](image-marker.png) `![literal](code-marker)`".into()),
            ContentBlock::Text("```md\n![example](resource-marker)\n```".into()),
        ].into())),
        message(Message::assistant_text("|a|b|c|\n|-|-|-|\n|`|![chart](cell-marker)|`|\n|a|`![literal](cell-example)`|c|")),
        message(Message::Assistant(
            vec![
                ContentBlock::Text("![ref][chart]\n\n".into()),
                ContentBlock::Text("[chart]: reference-marker.png\n\n```md\n".into()),
                ContentBlock::Text(
                    "![example](fenced-marker.png)\n```\n\n[report](build-report.md)\n\n![preview][shared] [report][shared]\n\n[shared]: shared-report.md".into(),
                ),
            ]
            .into(),
        )),
        message(Message::User(
            vec![ContentBlock::Image(image("iVBORw0KGgp1c2Vy"))].into(),
        )),
        message(Message::AbortedAssistant(
            AbortedAssistant {
                reasoning: "hidden-reasoning".into(),
                content: vec![
                    ContentBlock::Text("visible-reply".into()),
                    ContentBlock::Image(image("iVBORw0KGgp1c2Vy")),
                    ContentBlock::ToolCall(ToolCall::new(
                        "id".into(),
                        "patch-marker".into(),
                        serde_json::json!({"nested":[{"text":"diff-marker"}]}),
                    )),
                ],
                ..Default::default()
            }
            .into(),
        )),
        message(Message::ToolResult(result.into())),
        message(tool_result("orphan", "orphan-marker")),
    ]);
    for format in [
        RenderFormat::Html,
        RenderFormat::Markdown,
        RenderFormat::Json,
    ] {
        for flags in 0..8 {
            let (images, tools, timestamps) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
            let doc = rendered(
                &export,
                TranscriptOptions {
                    format,
                    images,
                    tools,
                    timestamps,
                },
            );
            if format == RenderFormat::Html {
                assert_eq!(doc.matches("<section id=").count(), 2);
            }
            let marker = match format {
                RenderFormat::Html => "<time",
                RenderFormat::Markdown => &chrono::DateTime::from_timestamp(1_700_000_050, 0)
                    .unwrap()
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string(),
                RenderFormat::Json => "1700000050",
            };
            for (needle, present) in [
                ("visible-prompt", true),
                ("image-marker", images),
                ("reference-marker", images),
                ("code-marker", true),
                ("fenced-marker", true),
                ("cell-marker", images),
                ("cell-example", true),
                ("build-report.md", true),
                ("shared-report.md", true),
                ("notice-marker", tools && images),
                ("notice-code", tools),
                ("card-marker", tools && images),
                ("literal-marker", tools),
                ("resource-marker", true),
                ("visible-reply", true),
                ("hidden-", false),
                ("iVBORw0KGgp1c2Vy", images),
                ("iVBORw0KGgp0b29s", images && tools),
                ("patch-marker", tools),
                ("result-marker", tools),
                ("orphan-marker", tools),
                ("diff-marker", tools),
                (marker, timestamps),
            ] {
                assert_eq!(doc.contains(needle), present, "{format:?} {flags} {needle}");
            }
        }
    }
}

// Covers: renderer cannot silently succeed after its caller rejects output.
// Owner: export writer
#[test]
fn bounded_sink_failure_propagates_in_every_format() {
    let export = export_with_messages(vec![message(Message::user_text("a complete sentence"))]);
    for format in [
        RenderFormat::Html,
        RenderFormat::Markdown,
        RenderFormat::Json,
    ] {
        let options = TranscriptOptions { format, ..FULL };
        let mut short = vec![0; rendered(&export, options).len() - 1];
        assert!(render_transcript(&export, options, &mut short.as_mut_slice()).is_err());
    }
}
