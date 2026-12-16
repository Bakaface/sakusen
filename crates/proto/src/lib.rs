//! Wire enums and `TaskInfo` for the socket protocol.
#![forbid(unsafe_code)]

pub mod agent;
pub mod frame;
pub mod json;
pub mod messages;
pub mod routine;
pub mod task;
pub mod track;
pub mod wire;
pub mod workflows;

pub use task::{BranchGraph, BranchWorktreeInfo, ChatInfo, CommitEntry, CreateTaskRequest, DiffFile, DiffLine, DiffState, FanoutChildInfo, FanoutParentInfo, FileStatus, Hunk, LineKind, PublishedItem, TaskCommits, TaskDiff, TaskInfo, rfc3339nano};
pub use agent::AgentInfo;
pub use routine::RoutineInfo;
pub use track::{CreateTrackRequest, TrackDetail, TrackInfo};
pub use frame::{FrameTooLong, LineBuffer, MAX_LINE};
pub use wire::{
    ClientFrame, ErrorCode, Event, Hello, LegacyError, LegacyKind, PROTOCOL, ProjectInfo, Reply, Request, RequestType,
    ServerFrame, StepInfo, WireError, decode_client_frame, encode, is_legacy_frame,
};
