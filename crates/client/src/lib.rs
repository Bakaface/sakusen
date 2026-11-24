//! Transport, waiter and actions shared by the CLI, TUI and MCP server.
#![forbid(unsafe_code)]

pub mod messages;
pub mod transport;
pub mod wait;

pub use transport::{Client, ConnectError, DialError, RequestError, ShutdownError, send_shutdown};
