//! The tools of a session that answers in a channel of the bot, and when it
//! has them.

use super::{
    super::{
        channel_pull_request, channel_reads, channel_shell, code_mode::ContextExposure,
        message_channel, pull_request, sessions, web,
    },
    AppToolSet,
};
use crate::{
    agent::AgentCapabilities,
    app::{bot::ChannelSession, pull_requests::PullRequestInbox},
    config::Config,
};

impl AppToolSet {
    /// Adds the tools of a session that answers in `channel`, to a set with
    /// no others: what they reach is `channel`'s to say.
    pub(crate) fn add_channel_tools(
        &mut self,
        channel: &ChannelSession,
        pull_requests: Option<&PullRequestInbox>,
        config: &Config,
    ) {
        let max_output_bytes = config.max_output_bytes;
        let recall = crate::session::recall::RecallStore::default();
        self.recall = Some(recall.clone());
        self.add_bundle(channel_reads::bundle(
            channel,
            max_output_bytes,
            self.seen_files.clone(),
        ));
        if let Some(inbox) = pull_requests {
            self.add_bundle(channel_pull_request::bundle(
                channel.clone(),
                inbox.clone(),
                max_output_bytes,
            ));
            let inbox = inbox.clone().in_channel(channel.clone());
            self.add_bundle(pull_request::watch_bundle(&inbox));
        }
        self.add_bundle(sessions::own_bundle(
            channel.clone(),
            self.session_search.clone(),
            recall,
            max_output_bytes,
        ));
        self.add_bundle(message_channel::bundle(channel.clone()));
        self.add_bundle(channel_shell::bundle(channel.clone(), max_output_bytes));
        self.add_bundle(web::sdk_bundle(
            config,
            &AgentCapabilities::all_host_tools(),
            rho_sdk::ProcessEnvironment::Empty.into(),
            self.web_access.clone(),
            self.credentials(),
            web::Audience::Channel,
        ));
        let code_mode = self.code_mode().clone();
        code_mode.set_mode(config.codemode.mode);
        // A provider's own search is asked for by offering `web_search`, so
        // this decides that too.
        let channel = channel.clone();
        code_mode.limit_to(move |name| match name {
            channel_shell::TOOL_NAME => channel.may_run_commands(),
            name if web::TOOLS.contains(&name) => channel.may_browse(),
            _ => true,
        });
        self.inventory
            .extend(&code_mode.orchestration_tools(), ContextExposure::Direct);
    }
}
