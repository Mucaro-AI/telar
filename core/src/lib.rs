//! Telar core: the agent engine shared by the CLI, the ACP server and the desktop app.

/// Features turned off with `TELAR_OFF` (a comma list), for ablations: eval runs
/// compare cost with and without them. Names: elide, compact, repo_map, lsp, nudges;
/// and user, which ignores this user's own setup (~/.claude, ~/.config/telar: skills,
/// agents, hooks, plugins, MCP servers, memory, settings). Evals always set that one.
pub fn off(feature: &str) -> bool {
    std::env::var("TELAR_OFF").is_ok_and(|v| v.split(',').any(|f| f.trim() == feature))
}

// The command line names the library as other programs do.
extern crate self as telar;

pub mod acp;
pub mod acp_server;
pub mod agent;
pub mod agents;
pub mod catalog;
pub mod checkpoint;
pub mod cli;
pub mod compact;
pub mod connect;
pub mod context;
pub mod creds;
pub mod curator;
pub mod eval;
pub mod evolve;
pub mod git;
pub mod history;
pub mod image;
pub mod perm;
pub mod providers;
pub mod recipe;
pub mod lsp;
pub mod mcp;
pub mod mcp_auth;
pub mod memory;
pub mod patch;
pub mod plugin;
pub mod profile;
pub mod session;
pub mod shell;
pub mod start;
pub mod tools;
pub mod tree;
pub mod usage;
pub mod workspace;
pub mod worktree;
