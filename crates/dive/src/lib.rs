//! Native Dive client. Only the local app holds the credentials. No command
//! accepts a tool name, raw RPC, arbitrary URL path or thread ID from the webview.
mod auth;
mod t3;
pub use auth::{connect, local_endpoint};
pub use t3::{Client, Run, Update};

pub type Result<T> = std::result::Result<T, String>;
