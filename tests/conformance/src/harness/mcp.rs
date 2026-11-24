//! Newline-delimited JSON-RPC client for `sakusen mcp` over stdio.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::process::detach;
use super::{COMMAND_TIMEOUT, H, STOP_GRACE, setup_fail};
use crate::harness::failure::assertion_fail;

/// One advertised tool.
#[derive(Debug, Clone)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

type Pending = Arc<Mutex<HashMap<u64, Sender<Value>>>>;

/// A running MCP client. Dropping it closes stdin and reaps the server.
pub struct Mcp {
    child: Mutex<Option<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    stderr: Arc<Mutex<String>>,
    pending: Pending,
    closed: Arc<Mutex<bool>>,
    next_id: Mutex<u64>,
}

impl H {
    /// Starts a client in the project directory. It needs a running daemon.
    pub fn mcp(&self) -> Mcp {
        self.start_mcp(Vec::new())
    }

    /// Starts a client with extra environment, such as `SAKUSEN_TASK_ID`.
    pub fn mcp_with_env<I, K, V>(&self, env: I) -> Mcp
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.start_mcp(env.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }

    fn start_mcp(&self, env: Vec<(String, String)>) -> Mcp {
        let mut cmd = Command::new(&self.sakusen);
        cmd.arg("mcp")
            .current_dir(&self.project_dir)
            .env_clear()
            .envs(self.env_with(&env))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        detach(&mut cmd);
        let mut child = cmd
            .spawn()
            .unwrap_or_else(|e| setup_fail(&format!("start mcp: {e}")));
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout piped");
        let stderr_pipe = child.stderr.take().expect("stderr piped");

        let stderr = Arc::new(Mutex::new(String::new()));
        let sink = stderr.clone();
        thread::spawn(move || {
            for line in BufReader::new(stderr_pipe).lines().map_while(Result::ok) {
                let mut guard = sink.lock().unwrap();
                guard.push_str(&line);
                guard.push('\n');
            }
        });

        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(Mutex::new(false));
        let reader_pending = pending.clone();
        let reader_closed = closed.clone();
        thread::spawn(move || {
            read_loop(stdout, &reader_pending);
            *reader_closed.lock().unwrap() = true;
            reader_pending.lock().unwrap().clear();
        });

        let mcp = Mcp {
            child: Mutex::new(Some(child)),
            stdin: Mutex::new(stdin),
            stderr,
            pending,
            closed,
            next_id: Mutex::new(0),
        };
        let params = json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "conformance", "version": "0"},
        });
        if let Err(e) = mcp.request("initialize", params) {
            setup_fail(&format!(
                "mcp initialize: {e}\nstderr: {}",
                mcp.stderr_text()
            ));
        }
        if let Err(e) = mcp.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        {
            setup_fail(&format!("mcp initialized: {e}"));
        }
        mcp
    }
}

fn read_loop(stdout: impl std::io::Read, pending: &Pending) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { return };
        let Ok(resp) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = resp["id"].as_u64() else {
            continue;
        };
        if let Some(sender) = pending.lock().unwrap().remove(&id) {
            let _ = sender.send(resp);
        }
    }
}

impl Mcp {
    fn stderr_text(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }

    fn send(&self, msg: &Value) -> Result<(), String> {
        let mut guard = self.stdin.lock().unwrap();
        let stdin = guard.as_mut().ok_or("mcp stdin closed")?;
        let mut line = msg.to_string();
        line.push('\n');
        stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|e| e.to_string())
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let (sender, receiver): (Sender<Value>, Receiver<Value>) = channel();
        let id = {
            let mut next = self.next_id.lock().unwrap();
            *next += 1;
            *next
        };
        self.pending.lock().unwrap().insert(id, sender);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .map_err(|e| format!("send {method}: {e}"))?;
        let timeout = COMMAND_TIMEOUT;
        let deadline = Instant::now() + timeout;
        loop {
            match receiver.recv_timeout(Duration::from_millis(50)) {
                Ok(resp) => {
                    if !resp["error"].is_null() {
                        return Err(format!(
                            "rpc error {}: {}",
                            resp["error"]["code"],
                            resp["error"]["message"].as_str().unwrap_or("")
                        ));
                    }
                    return Ok(resp["result"].clone());
                }
                Err(_) if *self.closed.lock().unwrap() => {
                    return Err(format!("{method}: server closed its output"));
                }
                Err(_) if Instant::now() > deadline => {
                    self.pending.lock().unwrap().remove(&id);
                    return Err(format!("{method}: no response after {timeout:?}"));
                }
                Err(_) => {}
            }
        }
    }

    /// Invokes a tool. `Err` reports a protocol-level failure; a tool-level
    /// error comes back as `(text, true)`.
    pub fn call(&self, tool: &str, args: Value) -> Result<(String, bool), String> {
        let args = if args.is_null() { json!({}) } else { args };
        let result = self.request("tools/call", json!({"name": tool, "arguments": args}))?;
        let is_error = result["isError"].as_bool().unwrap_or(false);
        let text = result["content"]
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter(|p| p["type"] == "text")
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        Ok((text, is_error))
    }

    /// Invokes a tool and treats a protocol-level failure as a setup failure.
    pub fn must_call(&self, tool: &str, args: Value) -> (String, bool) {
        match self.call(tool, args) {
            Ok(result) => result,
            Err(e) => setup_fail(&format!(
                "mcp call {tool}: {e}\nstderr: {}",
                self.stderr_text()
            )),
        }
    }

    fn list_tools(&self) -> Result<Vec<McpTool>, String> {
        let result = self.request("tools/list", json!({}))?;
        let tools = result["tools"]
            .as_array()
            .ok_or_else(|| format!("decode tools/list: {result}"))?;
        Ok(tools
            .iter()
            .map(|t| McpTool {
                name: t["name"].as_str().unwrap_or("").to_string(),
                description: t["description"].as_str().unwrap_or("").to_string(),
                input_schema: t["inputSchema"].clone(),
            })
            .collect())
    }

    /// Returns every advertised tool with its schema.
    pub fn list_tool_details(&self) -> Vec<McpTool> {
        match self.list_tools() {
            Ok(tools) => tools,
            Err(e) => assertion_fail(&format!("mcp tools/list: {e}")),
        }
    }

    /// Returns the advertised tool names.
    pub fn must_list_tools(&self) -> Vec<String> {
        match self.list_tools() {
            Ok(tools) => tools.into_iter().map(|t| t.name).collect(),
            Err(e) => setup_fail(&format!("mcp tools/list: {e}")),
        }
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        drop(self.stdin.lock().unwrap().take());
        let Some(mut child) = self.child.lock().unwrap().take() else {
            return;
        };
        let deadline = Instant::now() + STOP_GRACE;
        loop {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                return;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
