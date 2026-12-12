//! Everything on disk: transcripts in ~/.claude/projects, settings files, project files, git, saved logins, documents.

pub mod credentials;
pub mod documents;
pub mod export;
pub mod files;
pub mod git;
pub mod kanban;
pub mod hunks;
pub mod settings;
pub mod transcripts;
pub mod usage;
mod util;
