//! What a starting daemon makes of a queue an earlier one saved, whichever
//! moment that one ended at.
//!
//! A message leaves its queue only once its turn is recorded as begun, so
//! one that began may still be in the file. The session's last job tells
//! those of a command, which saves no message, and the session's own rows,
//! read as it loads, tell the rest ([`super::Queue::forget_begun`]).

use std::{collections::HashMap, sync::Arc};

use super::{new_turn, store::Saved, Message, State};
use crate::app::daemon_host::jobs::TurnRecord;

/// `saved` as this daemon goes on with it, `last` being the session's last
/// turn.
pub(super) fn loaded(saved: Saved, last: Option<&TurnRecord>) -> State {
    let mut cut_off = None;
    let messages: Vec<_> = saved
        .messages
        .into_iter()
        .filter(|message| {
            !last.is_some_and(|last| {
                last.began && last.key_digest.as_ref() == Some(&message.key)
                    || last.read_queued.contains(&message.key)
            })
        })
        .map(|message| {
            let steers = last.is_some_and(|last| last.queued_steers.contains(&message.key));
            match steers {
                true => Arc::new(Message {
                    steers,
                    ..(*message).clone()
                }),
                false => message,
            }
        })
        .map(|message| match last {
            // Its turn started and ended with the daemon, which clients were
            // told, so it runs as another.
            Some(last) if last.id == message.turn => {
                cut_off = Some(message.key.clone());
                Arc::new(new_turn(&message))
            }
            _ => message,
        })
        .collect();
    State {
        before_held: 0,
        held: !saved.run_on && !messages.is_empty(),
        messages,
        starting: None,
        unread: HashMap::new(),
        joins: HashMap::new(),
        taken_early: Vec::new(),
        problem: None,
        cut_off,
        settings_left: saved.settings.len(),
        settings: saved.settings,
    }
}

#[cfg(test)]
#[path = "load_tests.rs"]
mod tests;
