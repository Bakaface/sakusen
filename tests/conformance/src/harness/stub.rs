//! Controls the stub agent's responses and reads what it recorded.

use std::collections::HashMap;
use std::fmt::Display;
use std::fs;

use super::{DEFAULT_WAIT, H, id_string, read_lines, setup_fail};

/// One recorded stub invocation.
#[derive(Debug, Clone)]
pub struct StubCall {
    pub timestamp: String,
    pub purpose: String,
    pub cwd: String,
    pub step: String,
    pub env: HashMap<String, String>,
}

impl H {
    /// Sets the stub's result text for `step`.
    pub fn respond(&self, step: &str, text: &str) {
        self.write_at(&format!("{}/step-{step}.txt", self.responses_dir), text);
    }

    /// Sets the stub's fallback response.
    pub fn respond_default(&self, text: &str) {
        self.write_at(&format!("{}/default.txt", self.responses_dir), text);
    }

    /// Sets the stub's response for a summarizer purpose.
    pub fn respond_purpose(&self, purpose: &str, text: &str) {
        self.write_at(&format!("{}/{purpose}.txt", self.responses_dir), text);
    }

    /// Installs a bash script run in the worktree before `step` responds. In
    /// tmux mode the hook owns the sentinel and the session lifetime.
    pub fn hook(&self, step: &str, script: &str) {
        let body = if script.starts_with("#!") {
            script.to_string()
        } else {
            format!("#!/usr/bin/env bash\nset -euo pipefail\n{script}")
        };
        let path = format!("{}/step-{step}.hook.sh", self.responses_dir);
        self.write_at(&path, &body);
        self.make_executable(&path);
    }

    /// Returns recorded invocations for `purpose`; `""` returns all.
    pub fn stub_calls(&self, purpose: &str) -> Vec<StubCall> {
        read_lines(&self.stub_log)
            .iter()
            .filter_map(|line| {
                let parts: Vec<&str> = line.splitn(5, '\t').collect();
                if parts.len() < 4 || (!purpose.is_empty() && parts[1] != purpose) {
                    return None;
                }
                let env = parts
                    .get(4)
                    .map(|pairs| {
                        pairs
                            .split('|')
                            .filter_map(|kv| kv.split_once('='))
                            .map(|(k, v)| (k.to_string(), v.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                Some(StubCall {
                    timestamp: parts[0].to_string(),
                    purpose: parts[1].to_string(),
                    cwd: parts[2].to_string(),
                    step: parts[3].to_string(),
                    env,
                })
            })
            .collect()
    }

    /// Waits for at least `n` stub calls with `purpose`.
    pub fn wait_stub(&self, purpose: &str, n: usize) {
        self.eventually(
            DEFAULT_WAIT,
            &format!("{n} stub calls for purpose {purpose:?}"),
            || self.stub_calls(purpose).len() >= n,
        );
    }

    /// Returns the resolved prompt the stub saw for the task's step.
    pub fn captured_prompt(&self, id: impl Display, step: &str) -> String {
        let path = format!("{}/prompt-{}-{step}.txt", self.prompt_dir, id_string(id));
        self.eventually(DEFAULT_WAIT, &format!("captured prompt {path}"), || {
            fs::metadata(&path).is_ok()
        });
        fs::read_to_string(&path).unwrap_or_else(|e| setup_fail(&format!("read {path}: {e}")))
    }
}
