//! YAML loading, configuration tiers, the workflow compiler, and workflow edits
//! written back to the YAML files.
#![forbid(unsafe_code)]

mod agents;
mod cache;
pub mod cadence;
mod check;
mod fanout_check;
pub mod detect;
pub mod edit;
pub mod file;
mod git;
mod inputs;
mod load;
mod origin;
mod overlay;
pub mod messages;
pub mod notify;
mod pool;
mod project_root;
pub mod prompts;
mod resolved;
mod retry;
pub mod routines;
mod strict;
pub mod submitted;
mod submitted_tree;
mod tracks;
pub mod validate;
mod workflow;
mod yaml;

pub use load::{LoadError, load, load_for_run};
pub use cache::{Cache, Mode, Snapshot, load_tracked};
pub use agents::{Agent, AgentMode, IMPLICIT_AGENT, no_agent_configured};
pub use resolved::{Config, DEFAULT_IDLE_TIMEOUT, DEFAULT_STEP_TIMEOUT, DisplayOptions, ThemeMode, WorktreeSyncPaths};
pub use origin::{Provenance, Site, StepOrigin, Tier};
pub use overlay::apply_task_overlay;
pub use workflow::{BUILTIN_NAME, ExitCondition, Fanout, FanoutNode, LoopSpec, Parallel, Pins, Step, StepKind, Workflow};
pub use retry::{Retry, RetryPolicy};
pub use git::{DEFAULT_COMMIT_MESSAGE_TIMEOUT, DEFAULT_VERIFY_TIMEOUT, GitSettings};
pub use validate::{Diagnostic, Scope, ValidateError, diagnose};
pub use yaml::YamlError;
pub use project_root::{ProjectRootKind, canonical_path, find_project_root};
