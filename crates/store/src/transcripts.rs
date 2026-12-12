//! Conversations Claude Code stores in ~/.claude/projects/<cwd>/<session>.jsonl: listing, history, rename,
//! tag, delete, fork and search (port of the SDK's session functions and searchTranscripts/getSubagentHistory).

use anyhow::Result;
use mymux_core::types::{HistoryMessage, StoredSessionInfo, TranscriptHit};
use std::collections::BTreeMap;

/// Newest first; `cwd` limits to one project (and its worktrees), None lists all projects.
pub fn list_sessions(cwd: Option<&str>, limit: usize) -> Vec<StoredSessionInfo> { let _ = (cwd, limit); todo!() }
pub fn session_info(session_id: &str, cwd: Option<&str>) -> Option<StoredSessionInfo> { let _ = (session_id, cwd); todo!() }
/// The visible conversation chain (user/assistant/system messages along the latest branch).
pub fn session_messages(session_id: &str, cwd: Option<&str>) -> Result<Vec<HistoryMessage>> { let _ = (session_id, cwd); todo!() }
pub fn rename_session(session_id: &str, title: &str, cwd: Option<&str>) -> Result<()> { let _ = (session_id, title, cwd); todo!() }
/// Sets or clears the tag; "archived" hides the session from the list.
pub fn tag_session(session_id: &str, tag: Option<&str>, cwd: Option<&str>) -> Result<()> { let _ = (session_id, tag, cwd); todo!() }
pub fn delete_session(session_id: &str, cwd: Option<&str>) -> Result<()> { let _ = (session_id, cwd); todo!() }
/// Copies the transcript (up to and including `up_to_message_id`) into a new session; returns its id.
pub fn fork_session(session_id: &str, cwd: Option<&str>, up_to_message_id: Option<&str>, title: Option<&str>) -> Result<String> { let _ = (session_id, cwd, up_to_message_id, title); todo!() }
pub fn search_transcripts(query: &str, cwd: Option<&str>) -> Vec<TranscriptHit> { let _ = (query, cwd); todo!() }
/// Transcripts of the subagents a stored session started, keyed by agent id.
pub fn subagent_history(session_id: &str, cwd: Option<&str>, agent_ids: &[String]) -> BTreeMap<String, Vec<HistoryMessage>> { let _ = (session_id, cwd, agent_ids); todo!() }
