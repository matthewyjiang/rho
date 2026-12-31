use rho_bot::{
    test_support::{Fake, BOT, CHANNEL, JOHN},
    Bots,
};
use rho_gateways::discord::ids::AccountId;
use rho_other_agents::permission::PermissionMode;
use serde_json::{json, Value};
/// A live human mention answered through the real channel tool with a
/// scripted provider, not by constructing a pending approval.
pub async fn propose(fake: &Fake, bots: &Bots, id: u64, task: &str) {
    work_request(
        fake,
        bots,
        JOHN,
        id,
        "Please ask our lead to check the shipment.",
        json!({"target":"lead","task":task}),
        rho_bot::Modes {
            chosen: None,
            otherwise: PermissionMode::Bypass,
            runs_auto: true,
        },
    )
    .await;
}

pub async fn work_request(
    fake: &Fake,
    bots: &Bots,
    who: AccountId,
    id: u64,
    request: &str,
    arguments: Value,
    modes: rho_bot::Modes,
) {
    use rho_sdk::{
        model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall},
        provider::{ScriptedProvider, ScriptedTurn},
        Rho, SessionOptions,
    };
    let account = BOT;
    let text = format!("<@{account}> {request}");
    let session = rho_sdk::SessionId::from_string("channel").unwrap();
    let ask = fake.turn_on(bots, fake.wrote(id, who, CHANNEL, &text), session.as_str());
    let channel = bots.channel_session(CHANNEL, &session);
    channel.turn_began(rho_bot::Asker::At(ask.clone()));
    let mut tools = rho_sessions::tools::sdk_registry::AppToolSet::disabled();
    tools.add_channel_tools(
        crate::tools::sessions::host(crate::usage::ledger(cfg!(test))),
        &channel,
        /*pull_requests*/ None,
        &Default::default(),
    );
    let call = ToolCall::new("proposal".into(), "start_work".into(), arguments);
    let reply = |block| ScriptedTurn::completed(ModelResponse::Assistant(vec![block]));
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [
            reply(ContentBlock::ToolCall(call)),
            reply(ContentBlock::Text("Asked".into())),
        ],
    );
    let runtime = tools
        .tools()
        .iter()
        .cloned()
        .fold(Rho::builder().provider(provider), |builder, tool| {
            builder.tool_shared(tool)
        })
        .build()
        .unwrap();
    let model = runtime.session(SessionOptions::new()).await.unwrap();
    model.complete(text).await.unwrap();
    bots.answered(CHANNEL, &ask);
    bots.turn_with_work_was(CHANNEL, rho_bot::TurnWas::Finished, Some(modes));
}

mod session;

mod work;

mod handoff;

mod chat;

mod memory;

mod open_work;

mod watching;

mod projects;

mod answering;
