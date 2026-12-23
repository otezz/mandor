//! A chat session's conversation as data: claude's stream-json events in, what the screen
//! shows out. Nothing here knows about the toolkit.

pub mod diff;
pub mod info;
pub mod mcp;
pub mod model;
pub mod text;
pub mod tools;

pub use info::Info;
pub use model::{Ask, AskKind, ChatModel, Entry, Kind, Question, Queued, Signal, Step, Thought};
pub use tools::{Call, CallState};
