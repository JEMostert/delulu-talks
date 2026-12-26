//! Native Dive client. Only the local app holds the credentials. No command
//! accepts a tool name, raw RPC, arbitrary URL path or thread ID from the webview.
mod auth;
pub mod prompt;
mod reply;
mod t3;
pub use auth::{connect, connect_with, discover, local_endpoint, resume, runtime, Runtime, ACCESS};
pub use reply::{Card, Reply};
pub use t3::{Choice, Client, Fault, Launch, Model, Progress, Provider, Run, Said, Update};

pub type Result<T> = std::result::Result<T, String>;
