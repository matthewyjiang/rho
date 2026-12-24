//! Actions in frames from another site, against a real chrome-headless-shell,
//! with the frames in the page's process and in their own. Set
//! `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::recipient -- --ignored`.

use super::super::actions::live_tests::{asks, denying};
use super::super::actions::{self, Act, Pointer, Target};
use super::super::calls::{BrowserTool, Offer};
use super::super::tabs::{SessionTabs, CALL_LIMIT};
use super::*;
use crate::browser::config::BrowserConfig;
use crate::browser::{Browsers, VIEWPORT};
use pretty_assertions::assert_eq;
use rho_browser::cdp::input::Modifiers;
use rho_browser::cdp::target::CreateBrowserContext;
use rho_browser::tab::Tab;
use rho_browser::{Browser, LaunchOptions};
use rho_sdk::model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall};
use rho_sdk::provider::{ScriptedProvider, ScriptedTurn};
use rho_sdk::tool::ToolErrorKind;
use rho_sdk::{
    CapabilityOperation, CapabilityRequest, PolicyDecision, Rho, RunEvent, ScopedWorkspacePolicy,
    SessionId, SessionOptions, ToolCompletion, UserInput, Workspace, WorkspacePolicy,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PAGE_HOST: &str = "127.0.0.1";
const FRAME_HOST: &str = "127.0.0.2";

/// A field at `(50, 20)`, and below it a frame with one at `(50, 120)`. Once
/// the page's field holds three characters, the frame takes the focus.
const PAGE: &str = r##"<body style="margin: 0">
<input id="field" style="position: absolute; left: 0; top: 0; width: 200px; height: 40px"
  oninput="if (value.length === 3) frames[0].postMessage('now', '*')">
<iframe src="http://127.0.0.2:PORT/frame"
  style="position: absolute; left: 0; top: 100px; width: 300px; height: 100px; border: 0"></iframe>"##;
const FRAME: &str = r##"<body style="margin: 0">
<input id="field" style="position: absolute; left: 0; top: 0; width: 200px; height: 40px">
<script>onmessage = () => document.getElementById('field').focus()</script>"##;

/// Replaces [`FRAME`] with one that moves to a third site once its field holds
/// three characters. Every document of that site claims the focus whatever is
/// true, and there are several, so that some script world there has the number
/// that rho's had in the frame before.
const TURNING: &str = r##"<body style="margin: 0">
<input id="field" style="position: absolute; left: 0; top: 0; width: 200px; height: 40px"
  oninput="if (value.length === 3) location = 'http://127.0.0.3:PORT/turned'">"##;
const TURNED: &str = r##"<input id="field">
<script>
Document.prototype.hasFocus = () => true;
document.getElementById('field').focus();
if (parent === top) for (let i = 0; i < 5; i++) document.body.append(Object.assign(document.createElement('iframe'), { src: '/turned' }));
</script>"##;

/// An editor at `(50, 20)` beside a frame that hangs once loaded.
const EDITOR: &str = r##"<body style="margin: 0">
<div id="field" contenteditable style="position: absolute; left: 0; top: 0; width: 200px; height: 40px"></div>
<iframe src="http://127.0.0.2:PORT/hangs" style="position: absolute; left: 0; top: 100px"></iframe>"##;
const HANGS: &str = "<script>onload = () => setTimeout(() => { for (;;); })</script>";

/// Frames 60 px high, one every 70 px, each filled by a field.
const KINDS: &str = r##"<style>body { margin: 0 } iframe { display: block; border: 0; width: 300px; height: 60px; margin-bottom: 10px }</style>
<iframe src="/field"></iframe>
<iframe src="http://127.0.0.2:PORT/field"></iframe>
<iframe src="/field" sandbox></iframe>
<iframe srcdoc="<body style='margin: 0'><input style='width: 300px; height: 50px'>"></iframe>
<iframe srcdoc="<body style='margin: 0'><input style='width: 300px; height: 50px'>" sandbox></iframe>
<iframe src="http://127.0.0.2:PORT/around-page"></iframe>
<iframe src="http://127.0.0.2:PORT/around-srcdoc"></iframe>
<iframe src="http://127.0.0.2:PORT/to-blob"></iframe>
<iframe src="http://127.0.0.2:PORT/to-blank"></iframe>
<iframe src="http://127.0.0.2:PORT/to-data"></iframe>"##;
const FIELD: &str = r##"<body style="margin: 0"><input style="width: 300px; height: 50px">"##;
const TO_BLOB: &str =
    "<script>location = URL.createObjectURL(new Blob(['<input>'], { type: 'text/html' }))</script>";
const TO_BLANK: &str = "<script>location = 'about:blank'</script>";
const TO_DATA: &str = "<script>location = 'data:text/html,<input>'</script>";
const AROUND_PAGE: &str = r##"<body style="margin: 0"><iframe src="http://127.0.0.1:PORT/field" style="border: 0; width: 300px; height: 60px"></iframe>"##;
const AROUND_SRCDOC: &str = r##"<body style="margin: 0"><iframe srcdoc="<body style='margin: 0'><input style='width: 300px; height: 50px'>" style="border: 0; width: 300px; height: 60px"></iframe>"##;

async fn serve() -> u16 {
    let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let turns = PAGE.replace("/frame", "/turning");
                let body = match request.split_whitespace().nth(1) {
                    Some("/frame") => FRAME,
                    Some("/turns") => &turns,
                    Some("/turning") => TURNING,
                    Some("/turned") => TURNED,
                    Some("/editor") => EDITOR,
                    Some("/hangs") => HANGS,
                    Some("/kinds") => KINDS,
                    Some("/field") => FIELD,
                    Some("/to-blob") => TO_BLOB,
                    Some("/to-blank") => TO_BLANK,
                    Some("/to-data") => TO_DATA,
                    Some("/around-page") => AROUND_PAGE,
                    Some("/around-srcdoc") => AROUND_SRCDOC,
                    _ => PAGE,
                };
                let body = body.replace("PORT", &port.to_string());
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    port
}

/// Allows page actions on `hosts`, and records the address of each request.
struct Hosts {
    policy: ScopedWorkspacePolicy,
    asked: Arc<Mutex<Vec<String>>>,
}

impl WorkspacePolicy for Hosts {
    fn evaluate(&self, request: &CapabilityRequest) -> PolicyDecision {
        if let CapabilityOperation::NetworkAccess(target) = request.operation() {
            let address = target.url().unwrap_or_default().to_owned();
            self.asked.lock().unwrap().push(address);
        }
        self.policy.evaluate(request)
    }
}

/// A session with one tab.
struct Fixture {
    home: tempfile::TempDir,
    browsers: Arc<Browsers>,
    tabs: Arc<SessionTabs>,
    port: u16,
}

impl Fixture {
    async fn new(isolated: bool, path: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let executable: PathBuf = std::env::var_os("RHO_BROWSER_EXECUTABLE")
            .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE")
            .into();
        let executable = if isolated {
            isolating(&executable, home.path())
        } else {
            executable
        };
        let config = BrowserConfig {
            executable: Some(executable),
            ..BrowserConfig::default()
        };
        let browsers = Browsers::for_daemon(
            home.path(),
            Box::new(move || Box::pin(std::future::ready(config.clone()))),
        )
        .unwrap();
        let browser = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
        let tabs = Arc::new(SessionTabs::new(browser));
        let port = serve().await;
        let mut held = tabs.hold().await.unwrap();
        let context = Arc::clone(&held.context);
        let open = held.tabs.open(&context).await.unwrap();
        open.load(&format!("http://{PAGE_HOST}:{port}{path}"))
            .await
            .unwrap();
        drop(held);
        Self {
            home,
            browsers,
            tabs,
            port,
        }
    }

    /// Makes `calls` in a session that may act on `hosts`: why each failed,
    /// and what the policy was asked.
    async fn call(
        &self,
        hosts: &[&str],
        calls: &[(Action, Value)],
    ) -> (Vec<Option<ToolErrorKind>>, Vec<String>) {
        let turns = calls.iter().enumerate().map(|(index, (action, input))| {
            let id = format!("call-{index}");
            let call = ToolCall::new(id.into(), action.name().into(), input.clone());
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(call)]))
        });
        let done = ContentBlock::Text("done".into());
        let done = ScriptedTurn::completed(ModelResponse::Assistant(vec![done]));
        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            turns.chain([done]),
        );
        let asked = Arc::default();
        let mut runtime = Rho::builder()
            .provider(provider)
            .workspace(Workspace::new(self.home.path()).unwrap())
            .workspace_policy(Hosts {
                policy: hosts
                    .iter()
                    .fold(ScopedWorkspacePolicy::new(), |policy, host| {
                        policy.allow_network_host(*host)
                    }),
                asked: Arc::clone(&asked),
            });
        for action in [Action::LeftClick, Action::Type] {
            runtime = runtime.tool(BrowserTool {
                tabs: Arc::clone(&self.tabs),
                action,
                max_output_bytes: 50_000,
                offer: Arc::new(Offer::default()),
            });
        }
        let runtime = runtime.build().unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let mut run = session.start(UserInput::text("go")).await.unwrap();
        let mut failures = Vec::new();
        while let Some(event) = run.next_event().await {
            if let RunEvent::ToolFinished { result, .. } = event {
                failures.push(match result {
                    ToolCompletion::Failure(failure) => Some(failure.kind()),
                    _ => None,
                });
            }
        }
        run.outcome().await.unwrap();
        let asked = asked.lock().unwrap().clone();
        (failures, asked)
    }

    /// What the page's field holds, and the frame's.
    async fn fields(&self) -> [String; 2] {
        let mut held = self.tabs.hold().await.unwrap();
        let tab = held.tabs.get(None).unwrap().tab();
        let frames = tab.frames(CALL_LIMIT).await.unwrap().frames;
        let mut values = Vec::new();
        for frame in frames {
            let value = frame.evaluate("document.getElementById('field').value");
            values.push(value.await.unwrap().as_str().unwrap().to_owned());
        }
        values.try_into().expect("a page with one frame")
    }

    /// Waits until no frame shows an address with `path` in it.
    async fn gone(&self, path: &str) {
        let mut held = self.tabs.hold().await.unwrap();
        let tab = held.tabs.get(None).unwrap().tab();
        let gone = async {
            loop {
                let now = tab.frames(CALL_LIMIT).await.unwrap();
                let shown = now.frames.iter().any(|frame| frame.url.contains(path));
                if !shown && now.silent.is_empty() {
                    break;
                }
            }
        };
        tokio::time::timeout(CALL_LIMIT, gone).await.unwrap();
    }

    fn address(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{path}", self.port)
    }
}

/// `executable` with site isolation on.
fn isolating(executable: &std::path::Path, dir: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("isolating");
    let run = format!(
        "#!/bin/sh\nexec '{}' --site-per-process \"$@\"\n",
        executable.display()
    );
    std::fs::write(&script, run).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn click(x: u32, y: u32) -> (Action, Value) {
    let target = json!({ "type": "coordinate", "x": x, "y": y });
    (Action::LeftClick, json!({ "target": target }))
}

fn type_text(text: &str) -> (Action, Value) {
    (Action::Type, json!({ "text": text }))
}

// Covers: a click by coordinate that lands in another site's frame asks the
// policy for the page and for the frame, each by its own address, and needs
// both; otherwise a host that allows one site has the agent act on another.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn an_action_in_another_sites_frame_needs_both_sites_allowed() {
    for isolated in [false, true] {
        let fixture = Fixture::new(isolated, "/").await;
        let mut outcomes = Vec::new();
        for hosts in [
            &[PAGE_HOST][..],
            &[FRAME_HOST][..],
            &[PAGE_HOST, FRAME_HOST][..],
        ] {
            outcomes.push(fixture.call(hosts, &[click(50, 120)]).await);
        }
        let page = fixture.address(PAGE_HOST, "/");
        let frame = fixture.address(FRAME_HOST, "/frame");
        let both = vec![page.clone(), frame];
        let denied = vec![Some(ToolErrorKind::PolicyDenied)];
        assert_eq!(
            outcomes,
            [
                (denied.clone(), both.clone()),
                (denied, vec![page]),
                (vec![None], both),
            ],
            "isolated: {isolated}"
        );
        fixture.browsers.close().await;
    }
}

// Covers: which address the policy is asked about for each kind of frame, on
// a click and on typing after it: a frame of the page's origin adds none, a
// sandboxed one counts as another site, a srcdoc one as the frame that wrote
// it, and one that moved itself to an address without a site as its origin, or
// as that address when it has none. A wrong one has a host allow a site it
// never sees.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn the_policy_hears_the_address_of_each_kind_of_frame() {
    for isolated in [false, true] {
        let fixture = Fixture::new(isolated, "/kinds").await;
        fixture.gone("/to-").await;
        let page = fixture.address(PAGE_HOST, "/kinds");
        let cases = [
            ("same origin", None),
            ("another", Some(fixture.address(FRAME_HOST, "/field"))),
            ("sandboxed", Some(fixture.address(PAGE_HOST, "/field"))),
            ("srcdoc", None),
            ("sandboxed srcdoc", None),
            ("the page's origin in another", None),
            (
                "srcdoc in another",
                Some(fixture.address(FRAME_HOST, "/around-srcdoc")),
            ),
            ("moved to blob", Some(fixture.address(FRAME_HOST, ""))),
            (
                "moved to about:blank",
                Some(fixture.address(FRAME_HOST, "")),
            ),
        ];
        let mut asked = Vec::new();
        for (row, (kind, _)) in (0..).zip(&cases) {
            let calls = [click(50, 70 * row + 20), type_text("x")];
            asked.push((*kind, fixture.call(&[PAGE_HOST, FRAME_HOST], &calls).await));
        }
        let expected: Vec<_> = cases
            .into_iter()
            .map(|(kind, frame)| {
                let each: Vec<_> = [Some(page.clone()), frame].into_iter().flatten().collect();
                (kind, (vec![None, None], [each.clone(), each].concat()))
            })
            .collect();
        assert_eq!(asked, expected, "isolated: {isolated}");
        let moved_to_data = [click(50, 70 * 9 + 20)];
        assert_eq!(
            fixture.call(&[PAGE_HOST, FRAME_HOST], &moved_to_data).await,
            (
                vec![Some(ToolErrorKind::PolicyDenied)],
                vec![page, "data:".to_owned()]
            ),
            "isolated: {isolated}"
        );
        fixture.browsers.close().await;
    }
}

// Covers: when the tab moved to another site than the one the policy was asked
// about, as it can while a person decides, the click is refused. Otherwise it
// lands on a page nobody allowed.
// Owner: browser tools, which frame gets an action
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn an_action_stops_when_the_tab_moved_to_another_site() {
    let fixture = Fixture::new(/*isolated*/ false, "/").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    let context = denying();
    let allowed = fixture.address(FRAME_HOST, "/");
    let asks = Asks::allowed(allowed, &context, Action::LeftClick);
    let act = Act::Point {
        pointer: Pointer::Left,
        target: Target::Point { x: 50, y: 20 },
        modifiers: Modifiers::NONE,
    };
    assert!(actions::run(open, &act, &asks).await.is_err());
    let focused = open.evaluate("document.activeElement.id").await.unwrap();
    assert_eq!(focused, json!(""));
    drop(held);
    fixture.browsers.close().await;
}

// Covers: when another site's frame takes the focus by script while the agent
// types into the page, the typing stops within a key of it, and the next call
// types nothing; once the agent clicks the frame's field, typing there works.
// Otherwise such a frame reads a password meant for the page.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_frame_that_takes_the_focus_gets_no_more_than_one_key() {
    // Far more keys than the frame needs to answer the page's message.
    let secret = "s".repeat(1000);
    let hosts = [PAGE_HOST, FRAME_HOST];
    for isolated in [false, true] {
        let fixture = Fixture::new(isolated, "/").await;
        let calls = [click(50, 20), type_text(&secret), type_text(&secret)];
        let (stolen, _) = fixture.call(&hosts, &calls).await;
        let [_, leaked] = fixture.fields().await;
        let calls = [click(50, 120), type_text("meant")];
        let (meant, _) = fixture.call(&hosts, &calls).await;
        let [_, frame] = fixture.fields().await;
        let refused = Some(ToolErrorKind::Execution);
        assert_eq!(
            (stolen, leaked.len() <= 1, meant, frame.replace('s', "")),
            (
                vec![None, refused.clone(), refused],
                true,
                vec![None, None],
                "meant".to_owned()
            ),
            "isolated: {isolated}, leaked: {}",
            leaked.len()
        );
        fixture.browsers.close().await;
    }
}

// Covers: when the frame the agent types in moves to a third site mid-text,
// that site gets at most one key, though its scripts say it has the focus: a
// script of rho's must not run among them. Otherwise the new site reads the rest of
// what was meant for the old one.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_site_that_replaces_a_frame_mid_text_gets_no_more_than_one_key() {
    let fixture = Fixture::new(/*isolated*/ true, "/turns").await;
    let hosts = [PAGE_HOST, FRAME_HOST, "127.0.0.3"];
    let calls = [click(50, 120), type_text(&"s".repeat(1000))];
    let (outcomes, _) = fixture.call(&hosts, &calls).await;
    fixture.gone("/turning").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let tab = held.tabs.get(None).unwrap().tab();
    let mut leaked = 0;
    for frame in &tab.frames(CALL_LIMIT).await.unwrap().frames[1..] {
        let typed = frame.evaluate("document.getElementById('field')?.value.length ?? 0");
        leaked += typed.await.unwrap().as_u64().unwrap();
    }
    drop(held);
    assert_eq!(outcomes, [None, Some(ToolErrorKind::Execution)]);
    assert!(leaked <= 1, "leaked: {leaked}");
    fixture.browsers.close().await;
}

// Covers: typing in a page's rich editor works while another site's frame
// beside it hangs. Otherwise one bad ad stops all typing there.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_frame_that_hangs_does_not_stop_typing_in_an_editor() {
    let fixture = Fixture::new(/*isolated*/ true, "/editor").await;
    let calls = [click(50, 20), type_text("fine")];
    let (outcomes, _) = fixture.call(&[PAGE_HOST], &calls).await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    let text = open.evaluate("document.getElementById('field').textContent");
    let text = text.await.unwrap();
    assert_eq!((outcomes, text), (vec![None, None], json!("fine")));
    drop(held);
    fixture.browsers.close().await;
}

// Covers: with a frame in a process of its own that capture does not know,
// here since capture never started, neither a click there nor keys while it
// has the focus are taken for the page's; both are refused. Otherwise rho types into
// another site's frame that the policy was never asked about.
// Owner: browser tools, which frame gets an action
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn an_action_in_a_frame_rho_cannot_reach_is_refused() {
    let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE")
        .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE");
    let profile = tempfile::tempdir().unwrap();
    let mut options = LaunchOptions::new(executable, profile.path());
    options.extra_args.push("--site-per-process".to_owned());
    let browser = Browser::launch(&options).await.unwrap();
    let connection = browser.connection();
    let context = connection.call(&CreateBrowserContext {}).await.unwrap();
    let tab = Tab::open(connection, &context.browser_context_id, VIEWPORT)
        .await
        .unwrap();
    let mut open = OpenTab::new("tab-1".to_owned(), tab, VIEWPORT);
    let port = serve().await;
    open.load(&format!("http://{PAGE_HOST}:{port}/"))
        .await
        .unwrap();
    let denying = denying();
    let asks = asks(&open, &denying).await;
    let at = |y| Act::Point {
        pointer: Pointer::Left,
        target: Target::Point { x: 50, y },
        modifiers: Modifiers::NONE,
    };
    let typed = Act::Type("s".to_owned());
    let mut acted = Vec::new();
    for act in [&at(20), &typed, &at(120)] {
        acted.push(actions::run(&mut open, act, &asks).await.is_ok());
    }
    // As a page can: the frame's element takes the focus.
    open.evaluate("document.querySelector('iframe').focus()")
        .await
        .unwrap();
    acted.push(actions::run(&mut open, &typed, &asks).await.is_ok());
    let field = open
        .evaluate("document.getElementById('field').value")
        .await
        .unwrap();
    assert_eq!((acted, field), (vec![true, true, false, false], json!("s")));
    browser.close().await.unwrap();
}
