//! Daemon RPC, handlers and actors.
#![forbid(unsafe_code)]

mod branch_graph;
mod detach;
mod diff;
mod diff_parse;
mod dynamic;
mod fanout;
mod files;
mod flow;
mod handlers;
pub mod log;
mod messages;
mod reap;
mod registry;
mod retry;
mod routines;
mod rpc;
mod server;
mod steps;
mod tasks;
mod tracks;
mod tmux_monitor;
mod verify_fix;
mod workflows;
pub mod service;

pub use files::{StatusError, status};
pub use log::Log;
pub use server::{StartError, start};
pub use tasks::{fill_inherited_target, task_info, task_info_with_project};
