//! The tools of a session that answers in a channel of the bot, and when its
//! model is offered them.

use std::sync::Arc;

use rho_sdk::tool::ToolVisibility;

use super::{
    super::{
        channel_reads, channel_shell, code_mode::CodeModeSurface, message_channel, pull_request,
        sessions, web,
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
            pull_requests,
            max_output_bytes,
            self.seen_files.clone(),
        ));
        if let Some(inbox) = pull_requests {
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
        self.channel = Some(channel.clone());
    }
}

/// Offers a channel's model the shell and the web tools only while its turn may
/// use them. A provider's own search is asked for by offering `web_search`, so
/// this decides that too.
pub(super) struct ChannelTools {
    pub(super) tools: Arc<CodeModeSurface>,
    pub(super) channel: ChannelSession,
}

impl ToolVisibility for ChannelTools {
    fn is_advertised(&self, name: &str) -> bool {
        (name != channel_shell::TOOL_NAME || self.channel.may_run_commands())
            && (!web::TOOLS.contains(&name) || self.channel.may_browse())
            && self.tools.is_advertised(name)
    }
}
