//! Which frame of a tab gets an action, and whether it may.
//!
//! The session's policy is asked for the tab's page before every action. When
//! a frame of another origin gets the action, it is asked for that frame's
//! address too, as a request of its own, so that a host that decides by
//! address sees both sites.
//!
//! What the keyboard types goes to whatever has the focus, and a frame can
//! take that by script. So keys go to a foreign frame only if the agent's last
//! action in the tab was in its present document, such as a click on its
//! field.

use super::calls::authorize;
use super::schema::Action;
use super::tabs::{answer, execution, OpenTab};
use rho_browser::frames::{Frame, FramePath, Origin};
use rho_sdk::tool::{ToolContext, ToolError};
use rho_sdk::NetworkTarget;
use url::Url;

/// Asks the session's policy whether the tool may act on a page.
#[derive(Clone, Copy)]
pub(super) struct Asks<'a> {
    pub(super) context: &'a ToolContext,
    pub(super) action: Action,
}

impl Asks<'_> {
    pub(super) async fn act_on(&self, address: String) -> Result<(), ToolError> {
        let target = NetworkTarget::PageAction(address);
        authorize(self.context, target, self.action).await
    }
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
    /// What the policy is asked about, unless that is the page: the frame's
    /// URL, or for one without an http(s) URL, such as `about:srcdoc`, that of
    /// the nearest frame around it with one.
    address: Option<String>,
}

impl Recipient {
    async fn of(path: FramePath) -> Result<Self, String> {
        let (page, frame) = (path.page(), path.frame());
        if frame.document == page.document {
            return Ok(Self {
                frame: frame.clone(),
                foreign: None,
            });
        }
        let origins = async { tokio::try_join!(page.origin(), frame.origin()) };
        let (around, origin) = answer(origins).await?;
        let foreign = (!origin.is_same(&around)).then(|| {
            let web = |url: &str| url.starts_with("http://") || url.starts_with("https://");
            let addressed = path.outward().find(|frame| web(&frame.url));
            let addressed = addressed.unwrap_or(page);
            let name = match origin {
                Origin::Of(origin) => format!("a frame from {origin}"),
                Origin::Opaque => format!(
                    "a sandboxed frame from {}",
                    Url::parse(&addressed.url).map_or_else(
                        |_| "an unknown site".to_owned(),
                        |url| url.origin().ascii_serialization()
                    )
                ),
            };
            Foreign {
                name,
                address: (addressed.document != page.document).then(|| addressed.url.clone()),
            }
        });
        Ok(Self {
            frame: frame.clone(),
            foreign,
        })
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

impl OpenTab {
    /// The frame a pointer at `(x, y)` of the viewport acts on.
    pub(super) async fn recipient_at(&self, x: f64, y: f64) -> Result<Recipient, ToolError> {
        found(answer(self.tab().frame_at(x, y)).await).await
    }

    /// The frame that gets the keyboard's keys.
    async fn recipient_of_keys(&self) -> Result<Recipient, ToolError> {
        found(answer(self.tab().focused_frame()).await).await
    }
}

async fn found(path: Result<FramePath, String>) -> Result<Recipient, ToolError> {
    let recipient = match path {
        Ok(path) => Recipient::of(path).await,
        Err(error) => Err(error),
    };
    recipient.map_err(|error| {
        execution(format!(
            "rho could not tell which frame of the page would get this, so it stopped: {error}. Take a screenshot to see the page, then try again."
        ))
    })
}

/// Who gets the keys of one call, checked before each of them.
pub(super) struct Keyboard<'a> {
    asks: Asks<'a>,
    to: Option<Frame>,
    asked: bool,
}

impl<'a> Keyboard<'a> {
    pub(super) fn new(asks: Asks<'a>) -> Self {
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
    /// can still move the focus between this and the key. It took 0.2 to 0.4
    /// ms while nothing changed, a key 0.5 to 1.3 (chrome-headless-shell 158,
    /// Linux), so it runs before every key.
    pub(super) async fn ready(&mut self, open: &mut OpenTab) -> Result<(), ToolError> {
        if let Some(frame) = &self.to {
            if answer(async { Ok::<_, String>(frame.holds_focus().await) }).await == Ok(true) {
                return Ok(());
            }
        }
        let recipient = open.recipient_of_keys().await?;
        if let Some(foreign) = &recipient.foreign {
            if open.acted_in.as_ref() != Some(&recipient.frame.document) {
                return Err(execution(format!(
                    "The keyboard focus is in {}, and your last action in this tab was not in that frame, so its site would get what is meant for another. Click the field you mean first, then go on.",
                    foreign.name
                )));
            }
            if !self.asked {
                recipient.ask(&self.asks).await?;
                self.asked = true;
                open.recipient_of_keys().await?.still(&recipient)?;
            }
        }
        open.acts_in(&recipient);
        self.to = Some(recipient.frame);
        Ok(())
    }
}

// Site isolation is turned on by a shell script around the browser.
#[cfg(all(test, unix))]
#[path = "recipient_live_tests.rs"]
mod live_tests;
