//! One module per subcommand family. Each exposes the `fn(&Cli, …) -> ExitCode`
//! that `main` dispatches to; the shared plumbing lives in [`common`].

pub mod agent;
mod agent_common;
pub mod agent_rpc;
pub mod cargo;
pub mod chat;
pub mod common;
pub mod comply;
pub mod index;
mod memosy_hook;
pub mod plan;
pub mod queue;
pub mod replay;
pub mod run;
pub mod swarm;
pub mod trace;
