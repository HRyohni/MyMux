//! Types and pure logic shared by every mymux crate.

pub mod browser;
pub mod debug_log;
pub mod events;
pub mod fuzzy;
pub mod i18n;
pub mod pie;
pub mod search;
pub mod team;
pub mod types;

pub use browser::BrowserHost;
pub use events::{AgentEvent, EventSender};
pub use i18n::{t, tv};
