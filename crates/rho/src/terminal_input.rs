//! Reads keys, pastes and mouse events from the terminal, for the full-screen
//! TUI and for prompts printed outside it. It draws nothing.

pub(crate) mod inline_prompt_input;
pub(crate) mod paste_mode;
pub(crate) mod terminal_events;
