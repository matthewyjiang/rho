//! Which frame of a tab gets an action, and whether it may.
//!
//! The session's policy is asked for the tab's page before every action. When
//! a frame of another origin gets the action, it is asked for that frame's
//! address too, as a request of its own, so that a host that decides by
//! address sees both sites. An action stops when the tab has moved to another
//! site than the one the policy was asked about.
//!
//! What the keyboard types goes to whatever has the focus, and a frame can
//! take that by script. So keys go to a foreign frame only if the agent's last
//! action in the tab was in its present document, such as a click on its
//! field.

use super::calls::authorize;
use super::schema::Action;
use super::tabs::{answer, execution, OpenTab};
use super::text;
use rho_browser::frames::{DocumentId, Frame, FrameError, FramePath, Origin};
use rho_sdk::tool::{ToolContext, ToolError};
use rho_sdk::NetworkTarget;
use std::future::Future;
use url::Url;

/// Asks the session's policy whether the tool may act on a page.
pub(super) struct Asks<'a> {
    context: &'a ToolContext,
    action: Action,
    /// The address of the tab's page, which the policy allowed.
    page: String,
}

impl<'a> Asks<'a> {
    /// Asks about the tab's `page`, for an action in the tab.
    pub(super) async fn about(
        page: String,
        context: &'a ToolContext,
        action: Action,
    ) -> Result<Self, ToolError> {
        let asks = Self {
            context,
            action,
            page,
        };
        asks.act_on(asks.page.clone()).await?;
        Ok(asks)
    }

    #[cfg(test)]
    pub(super) fn allowed(page: String, context: &'a ToolContext, action: Action) -> Self {
        Self {
            context,
            action,
            page,
        }
    }

    async fn act_on(&self, address: String) -> Result<(), ToolError> {
        let target = NetworkTarget::PageAction(address);
        authorize(self.context, target, self.action).await
    }

    /// The frame a pointer at `(x, y)` of `open`'s viewport acts on.
    pub(super) async fn recipient_at(
        &self,
        open: &OpenTab,
        x: f64,
        y: f64,
    ) -> Result<Recipient, ToolError> {
        self.recipient(open.tab().frame_at(x, y)).await
    }

    /// The frame that gets the keyboard's keys.
    async fn recipient_of_keys(&self, open: &OpenTab) -> Result<Recipient, ToolError> {
        self.recipient(open.tab().focused_frame()).await
    }

    async fn recipient(
        &self,
        path: impl Future<Output = Result<FramePath, FrameError>>,
    ) -> Result<Recipient, ToolError> {
        let unclear = |error| {
            execution(format!(
                "rho could not tell which frame of the page would get this, so it stopped: {error}. Take a screenshot to see the page, then try again."
            ))
        };
        let path = answer(path).await.map_err(unclear)?;
        let page = &path.page().url;
        // The browser's own page for a failed load goes by the URL that failed.
        if !page.starts_with("chrome-error:") && site(page) != site(&self.page) {
            return Err(execution(format!(
                "The tab moved to {} meanwhile, so rho stopped. Take a screenshot to see the page.",
                text::url(page)
            )));
        }
        Recipient::of(&path).await.map_err(unclear)
    }
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// The scheme, host and port of `url`, if it has them.
fn site(url: &str) -> Option<String> {
    let origin = Url::parse(url).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// The frame that gets an action.
pub(super) struct Recipient {
    pub(super) frame: Frame,
    /// Set when its origin is not the page's.
    foreign: Option<Foreign>,
}

struct Foreign {
    /// Such as `a frame from https://example.com`.
    name: String,
    /// What the policy is asked about, unless that is the page.
    address: Option<String>,
}

impl Recipient {
    async fn of(path: &FramePath) -> Result<Self, String> {
        let (page, frame) = (path.page(), path.frame());
        let mut recipient = Self {
            frame: frame.clone(),
            foreign: None,
        };
        if frame.document == page.document {
            return Ok(recipient);
        }
        let origins = async { tokio::try_join!(page.origin(), frame.origin()) };
        let (around, origin) = answer(origins).await?;
        if !origin.is_same(&around) {
            let address = address(path).await?;
            let at = address.as_deref().unwrap_or(&page.url);
            let at = site(at).unwrap_or_else(|| format!("a {at} address"));
            let name = match origin {
                Origin::Of(origin) => format!("a frame from {origin}"),
                Origin::Opaque => format!("a sandboxed frame from {at}"),
            };
            recipient.foreign = Some(Foreign { name, address });
        }
        Ok(recipient)
    }

    pub(super) fn is_foreign(&self) -> bool {
        self.foreign.is_some()
    }

    /// Asks the policy about the frame, once it allowed the page.
    pub(super) async fn ask(&self, asks: &Asks<'_>) -> Result<(), ToolError> {
        match self.foreign.as_ref().and_then(|it| it.address.clone()) {
            Some(address) => asks.act_on(address).await,
            None => Ok(()),
        }
    }

    /// `Ok` unless this is a foreign frame's document other than `allowed`,
    /// the one the policy allowed: asking can take as long as a person does,
    /// and the page can change at any time.
    pub(super) fn still(&self, allowed: &Self) -> Result<(), ToolError> {
        match &self.foreign {
            Some(foreign) if self.frame.document != allowed.frame.document => {
                Err(execution(format!(
                    "The page changed meanwhile: {} would get this now, so rho stopped. Take a screenshot to see the page.",
                    foreign.name
                )))
            }
            _ => Ok(()),
        }
    }
}

/// What the policy is asked about the innermost frame of `path`, or `None`
/// for the page's own address: the frame's URL, or without an http(s) one,
/// whose the document is.
///
/// Its parent wrote an `about:srcdoc` document. Any other, such as a `blob:`
/// one, may be the frame's own doing, so the frames around it say nothing about
/// it: its origin does, or if it has none, the bare scheme, which a policy
/// that knows only sites denies.
async fn address(path: &FramePath) -> Result<Option<String>, String> {
    for frame in path.outward() {
        if frame.document == path.page().document {
            return Ok(None);
        }
        if is_web(&frame.url) {
            return Ok(Some(frame.url.clone()));
        }
        if frame.url == "about:srcdoc" {
            continue;
        }
        return Ok(Some(match answer(frame.origin()).await? {
            Origin::Of(origin) => origin,
            Origin::Opaque => {
                let scheme = frame.url.split(':').next().unwrap_or_default();
                format!("{scheme}:")
            }
        }));
    }
    Ok(None)
}

/// The document of the frame from another site that the agent's last action in
/// a tab was in, if it was in one: only there may its keys go.
#[derive(Debug, Default)]
pub(super) struct ActedIn(Option<DocumentId>);

impl ActedIn {
    /// The agent clicks or types in `recipient`.
    pub(super) fn acts(&mut self, recipient: &Recipient) {
        self.0 = recipient
            .is_foreign()
            .then(|| recipient.frame.document.clone());
    }

    /// The agent's pointer is over `recipient`, which is no reason to type
    /// there.
    pub(super) fn hovers(&mut self, recipient: &Recipient) {
        if !self.is(recipient) {
            self.clear();
        }
    }

    /// The agent acts in the page itself, or someone else acted.
    pub(super) fn clear(&mut self) {
        self.0 = None;
    }

    fn is(&self, recipient: &Recipient) -> bool {
        self.0.as_ref() == Some(&recipient.frame.document)
    }
}

/// Who gets the keys of one call, checked before each of them.
pub(super) struct Keyboard<'a> {
    asks: &'a Asks<'a>,
    to: Option<Frame>,
    asked: bool,
}

impl<'a> Keyboard<'a> {
    pub(super) fn new(asks: &'a Asks<'a>) -> Self {
        Self {
            asks,
            to: None,
            asked: false,
        }
    }

    /// The frame the last key went to.
    pub(super) fn frame(&self) -> Option<&Frame> {
        self.to.as_ref()
    }

    /// `Ok` when the next key goes where the agent types, and may. A script
    /// can still move the focus between this and the key. While nothing
    /// changed it took 0.3 ms, a key 0.5 to 1.3 (medians,
    /// chrome-headless-shell 158, Linux), so it runs before every key.
    pub(super) async fn ready(&mut self, open: &mut OpenTab) -> Result<(), ToolError> {
        if let Some(frame) = &self.to {
            if answer(async { Ok::<_, String>(frame.holds_focus().await) }).await == Ok(true) {
                return Ok(());
            }
        }
        let recipient = self.asks.recipient_of_keys(open).await?;
        if let Some(foreign) = &recipient.foreign {
            if !open.acted_in.is(&recipient) {
                return Err(execution(format!(
                    "The keyboard focus is in {}, and your last action in this tab was not in that frame, so its site would get what is meant for another. Click the field you mean first, then go on.",
                    foreign.name
                )));
            }
            if !self.asked {
                recipient.ask(self.asks).await?;
                self.asked = true;
                self.asks.recipient_of_keys(open).await?.still(&recipient)?;
            }
        }
        open.acted_in.acts(&recipient);
        self.to = Some(recipient.frame);
        Ok(())
    }
}

// Site isolation is turned on by a shell script around the browser.
#[cfg(all(test, unix))]
#[path = "recipient_live_tests.rs"]
mod live_tests;
