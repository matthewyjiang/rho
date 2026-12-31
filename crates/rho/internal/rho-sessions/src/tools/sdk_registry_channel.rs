//! The tools of a session that answers in a channel of the bot, and when it
//! has them.

use super::{
    super::{channel_shell, code_mode::ContextExposure, pull_request, read_pull_request, web},
    AppToolSet,
};
use crate::agent::AgentCapabilities;
use crate::config::Config;
use rho_bot::ChannelSession;
use rho_pull_requests::PullRequestInbox;

impl AppToolSet {
    /// Adds the tools of a session that answers in `channel`, to a set with
    /// no others: what they reach is `channel`'s to say.
    pub fn add_channel_tools(
        &mut self,
        session_host: super::SessionHost,
        channel: &ChannelSession,
        pull_requests: Option<&PullRequestInbox>,
        config: &Config,
    ) {
        let max_output_bytes = config.max_output_bytes;
        let recall = crate::session::recall::RecallStore::default();
        self.recall = Some(recall.clone());
        self.add_bundle((session_host.tools)(super::LiveTool::ChannelReads {
            channel,
            max_output_bytes,
            seen_files: self.seen_files.clone(),
        }));
        if let Some(inbox) = pull_requests {
            self.add_bundle(pull_request::watch_bundle(inbox, Some(channel)));
            self.add_bundle(read_pull_request::bundle(
                inbox.clone(),
                Some(channel.clone()),
                max_output_bytes,
            ));
        }
        self.add_bundle((session_host.tools)(super::LiveTool::Channel {
            channel,
            binding: self.session_search.clone(),
            recall,
            max_output_bytes,
        }));
        self.add_bundle((session_host.tools)(super::LiveTool::ChannelMessages(
            channel.clone(),
        )));
        self.add_bundle(channel_shell::bundle(channel.clone(), max_output_bytes));
        for bundle in web::sdk_bundles(
            config,
            (
                &AgentCapabilities::all_host_tools(),
                /*scripts_only*/ &AgentCapabilities::default(),
            ),
            rho_sdk::ProcessEnvironment::Empty.into(),
            self.web_access.clone(),
            self.credentials(),
            web::Audience::Channel,
        ) {
            self.add_bundle(bundle);
        }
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
