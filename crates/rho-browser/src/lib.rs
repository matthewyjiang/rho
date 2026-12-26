//! rho's browser engine driver: it launches chrome-headless-shell and speaks
//! the Chrome DevTools Protocol (CDP) to it over `--remote-debugging-pipe`.
//!
//! The pipe means the browser opens no debug port, so no other local process
//! can attach to it, and the browser exits when rho closes its end of the pipe
//! or dies.
//!
//! [`Browser::launch`] starts a browser and returns once it answers CDP.
//! [`Connection`] multiplexes one pipe: overlapping [`Connection::call`]s pair
//! with their responses by id, and events reach subscribers by session.
//! [`Connection::attach`] attaches to a target, such as a tab, in flattened
//! mode, and returns the [`PageSession`] whose calls and events are scoped to
//! it.
//!
//! [`guard::install`] has the browser check every page and frame load
//! before it is sent. [`proxy::Proxy`] carries every connection the browser
//! makes, so the caller looks each host up once and decides where it goes.
//!
//! [`downloads::Downloads`] saves what one user of the browser downloads
//! under safe names, within limits, and says what became of each.
//!
//! [`tab::Tab`] opens a tab at a fixed viewport and waits for the pages it
//! loads to be ready to read. [`screencast::Screencast`] streams a tab's
//! frames as it draws. [`frames`] lists the frames of its page, whichever
//! process each runs in, and tells which one an input goes to.
//!
//! [`capture::Capture`] keeps what each tab logs and requests, from the
//! moment it opens.
//!
//! [`cdp`] holds the typed subset of the protocol that rho uses. A command
//! outside it can still be sent with [`Connection::call_raw`].
//!
//! [`install::Install`] downloads the chrome-headless-shell build this
//! release pins, checks it against the pinned sha256 and unpacks it.
//! [`diagnose::diagnose`] explains a browser that will not start.
//!
//! This crate knows nothing about agent tools, permissions or rho sessions;
//! the rho daemon builds those on top.

pub mod capture;
pub mod cdp;
mod connection;
pub mod diagnose;
pub mod downloads;
mod error;
pub mod frames;
pub mod guard;
pub mod install;
mod launch;
pub mod manager;
mod pipe;
mod process;
pub mod proxy;
pub mod screencast;
pub mod tab;

pub use connection::{Connection, Event, EventStream, PageSession, StreamEnd, EVENT_BUFFER};
pub use error::{CdpError, CloseReason, Crash, LaunchError};
pub use launch::{Browser, LaunchOptions, Sandbox};
