//! Drives the Claude Code CLI over its stream-json control protocol (what the TypeScript Agent SDK does).

pub mod manager;
pub mod mcp;
pub mod process;
pub mod tools;

pub use manager::AgentManager;
