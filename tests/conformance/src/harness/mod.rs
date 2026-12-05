//! One `H` is one isolated Sakusen installation owned by a single test: its own
//! root, HOME, XDG config dir, tmux server and PATH.
//!
//! `must_*` helpers and setup steps fail with the setup marker. Every other
//! helper fails as a plain assertion.

mod daemon;
mod failure;
mod fixture;
mod golden;
mod mcp;
mod process;
mod stub;
mod tui;

pub use failure::subtests;
pub use failure::{ASSERTION_MARKER, PANIC_MARKER, SETUP_MARKER, SKIP_MARKER, setup_fail};
pub use fixture::CrashFixture;
pub use mcp::{Mcp, McpTool};
pub use process::{Output, sweep};
pub use stub::StubCall;
pub use tui::{Screen, TUI_WAIT, Tui, TuiOpts};

use process::RunSpec;
use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::fs;
use std::io::{PipeWriter, pipe};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const STUB_AGENT: &[u8] = include_bytes!("stub-agent.sh");

const POLL_INTERVAL: Duration = Duration::from_millis(50);
const DEFAULT_WAIT: Duration = Duration::from_secs(45);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const DAEMON_READY_LIMIT: Duration = Duration::from_secs(40);
const STOP_GRACE: Duration = Duration::from_secs(2);
const MAX_CONSISTENTLY: Duration = Duration::from_secs(2);
/// Hard-coded so `kill` still resolves when an isolated PATH would hide it.
const KILL_BIN: &str = "/bin/kill";

/// One isolated Sakusen installation owned by a single test.
pub struct H {
    pub root: String,
    pub home: String,
    pub project_dir: String,
    pub bin_dir: String,
    pub stub_path: String,

    responses_dir: String,
    stub_log: String,
    prompt_dir: String,
    shim_log: String,
    notify_log: String,
    daemon_log: String,
    sakusen: String,
    pub(crate) tmux_socket: String,
    git_bin: String,
    real_tmux: String,
    env: Mutex<Vec<(String, String)>>,

    daemon: Mutex<Option<Child>>,
    allowed: Mutex<HashSet<String>>,
    projects: AtomicU32,
    tuis: AtomicU32,
    editors: AtomicU32,
    pub(crate) soft_failures: Mutex<Vec<String>>,
    pub(crate) cleanup_failures: Mutex<Vec<String>>,
    _lifeline: PipeWriter,
}

const _: () = {
    const fn assert_sync<T: Sync>() {}
    assert_sync::<H>();
};

fn run_id() -> String {
    std::env::var("CONF_RUN_ID")
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| "x".to_string())
}

fn random_suffix(attempt: u32) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!(
        "{:x}{:x}",
        std::process::id() ^ nanos.rotate_left(attempt),
        attempt
    )
}

/// Creates the short root under /tmp, canonicalized so paths stay within the
/// 104-byte socket limit on macOS.
fn make_root() -> Result<String, String> {
    let id = run_id();
    for attempt in 0..64 {
        let candidate = format!("/tmp/c{id}-{}", random_suffix(attempt));
        match fs::create_dir(&candidate) {
            Ok(()) => {
                let resolved = fs::canonicalize(&candidate)
                    .map_err(|e| format!("resolve root {candidate}: {e}"))?;
                return Ok(resolved.to_string_lossy().into_owned());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("create root {candidate}: {e}")),
        }
    }
    Err("could not create a unique root under /tmp".to_string())
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| {
            fs::metadata(candidate)
                .map(|m| m.is_file())
                .unwrap_or(false)
        })
}

fn resolved_dir(name: &str) -> String {
    let path =
        find_on_path(name).unwrap_or_else(|| setup_fail(&format!("{name} not found on PATH")));
    let resolved = fs::canonicalize(&path).unwrap_or(path);
    resolved
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Resolves one of the suite's own binaries. nextest names it in
/// `NEXTEST_BIN_EXE_<name>`; otherwise it is searched for in the directories
/// above the test executable, since Cargo's build-dir layout varies by version.
pub(crate) fn sibling_binary(name: &str) -> PathBuf {
    if let Some(path) = std::env::var_os(format!("NEXTEST_BIN_EXE_{name}")) {
        return PathBuf::from(path);
    }
    let exe = std::env::current_exe()
        .unwrap_or_else(|e| setup_fail(&format!("resolve current exe: {e}")));
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| setup_fail(&format!("{name} not built above {}", exe.display())))
}

/// Starts the detached reaper that cleans `root` if this process dies without
/// running Drop. Its stdin is the read end of the lifeline pipe, and the root
/// travels in its environment so its command line never matches a root sweep.
fn start_reaper(root: &str, tmux_socket: &str) -> Result<PipeWriter, String> {
    let (reader, writer) = pipe().map_err(|e| format!("create lifeline pipe: {e}"))?;
    let reaper = sibling_binary("conformance-reaper");
    let mut cmd = Command::new(reaper);
    cmd.env_clear()
        .env("CONF_REAPER_ROOT", root)
        .env("CONF_REAPER_TMUX", tmux_socket)
        .stdin(Stdio::from(reader))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if std::env::var("CONF_KEEP").as_deref() == Ok("1") {
        cmd.env("CONF_KEEP", "1");
    }
    process::detach(&mut cmd);
    cmd.spawn().map_err(|e| format!("start reaper: {e}"))?;
    Ok(writer)
}

/// Returns the content-addressed copy of `body` beside the suite's binaries,
/// creating it atomically so concurrent tests can race safely. Read-only, so a
/// write through a test's link fails instead of changing it for every test.
fn shared_script(name: &str, body: &str) -> std::io::Result<PathBuf> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::os::unix::fs::PermissionsExt;

    let mut hasher = DefaultHasher::new();
    body.hash(&mut hasher);
    let dir = sibling_binary("conformance-reaper").with_file_name("conformance-scripts");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{:016x}-{name}", hasher.finish()));
    if !path.exists() {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{name}.{}.{unique}", std::process::id()));
        fs::write(&temp, body)?;
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o555))?;
        fs::rename(&temp, &path)?;
    }
    Ok(path)
}

/// `id` may be any integer, a string or a decoded JSON number.
fn id_string(id: impl Display) -> String {
    id.to_string().trim_matches('"').to_string()
}

impl H {
    pub fn new() -> H {
        H::build(HashMap::new())
    }

    /// Adds variables to the environment of every process the harness runs.
    pub fn with_env<I, K, V>(env: I) -> H
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        H::build(env.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }

    fn build(extra_env: HashMap<String, String>) -> H {
        failure::install_panic_hook();
        let bin = std::env::var("SAKUSEN_CONFORMANCE_BIN").unwrap_or_default();
        if bin.is_empty() {
            setup_fail("SAKUSEN_CONFORMANCE_BIN is not set; run tests/conformance/run.sh");
        }
        let root = make_root().unwrap_or_else(|e| setup_fail(&e));
        let base = root.rsplit('/').next().unwrap_or("x");
        let tmux_socket = format!("conf{base}");
        // Nothing owns the root until the reaper runs.
        let lifeline = start_reaper(&root, &tmux_socket).unwrap_or_else(|e| {
            let _ = fs::remove_dir(&root);
            setup_fail(&e)
        });

        let join = |rel: &str| format!("{root}/{rel}");
        let h = H {
            home: join("home"),
            project_dir: join("project"),
            bin_dir: join("bin"),
            stub_path: join("stub-agent.sh"),
            responses_dir: join("responses"),
            stub_log: join("stub.log"),
            prompt_dir: join("prompts"),
            shim_log: join("shims.log"),
            notify_log: join("notifications.log"),
            daemon_log: join("daemon.log"),
            sakusen: join("bin/sakusen"),
            tmux_socket,
            git_bin: String::new(),
            real_tmux: String::new(),
            env: Mutex::new(Vec::new()),
            daemon: Mutex::new(None),
            allowed: Mutex::new(HashSet::new()),
            projects: AtomicU32::new(0),
            tuis: AtomicU32::new(0),
            editors: AtomicU32::new(0),
            soft_failures: Mutex::new(Vec::new()),
            cleanup_failures: Mutex::new(Vec::new()),
            _lifeline: lifeline,
            root,
        };
        // H exists from here on, so its Drop cleans up after a setup failure.
        let tmux_dir = format!("{}/tmux", h.root);
        for dir in [
            &h.home,
            &tmux_dir,
            &h.bin_dir,
            &h.project_dir,
            &h.responses_dir,
            &h.prompt_dir,
        ] {
            if let Err(e) = fs::create_dir_all(dir) {
                setup_fail(&format!("mkdir {dir}: {e}"));
            }
        }
        h.link_shared_script(&h.stub_path, std::str::from_utf8(STUB_AGENT).unwrap_or(""));
        h.write_at(
            &format!("{}/default.txt", h.responses_dir),
            "stub response\n",
        );
        let (git_bin, real_tmux) = h.write_shims(&bin);
        let mut h = h;
        h.git_bin = git_bin;
        h.real_tmux = real_tmux;
        h.build_env(&tmux_dir, extra_env);
        h.init_repo(&h.project_dir.clone());
        h
    }

    fn make_executable(&self, path: &str) {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = fs::set_permissions(path, fs::Permissions::from_mode(0o755)) {
            setup_fail(&format!("chmod {path}: {e}"));
        }
    }

    /// Returns the git path for later git commands and the real tmux binary.
    fn write_shims(&self, bin: &str) -> (String, String) {
        let real_tmux =
            find_on_path("tmux").unwrap_or_else(|| setup_fail("tmux not found on PATH"));
        let git = find_on_path("git").unwrap_or_else(|| setup_fail("git not found on PATH"));
        // Shims are shared between tests, so each finds its sandbox through $0.
        let mut shims: Vec<(String, String)> = vec![(
            "tmux".to_string(),
            format!(
                "unset TMUX\nroot=\"${{0%/bin/tmux}}\"\nexec '{}' -L \"conf${{root##*/}}\" \"$@\"\n",
                real_tmux.display()
            ),
        )];
        // A `git worktree add` leaves half-written admin files that any command
        // scanning worktrees dies on, which fails tasks at random. The lock is
        // per sandbox and records its holder, so only a dead holder's lock is broken.
        shims.push((
            "git".to_string(),
            format!(
                "real='{git}'\nargs=(\"$@\")\ni=0\nwhile [ \"$i\" -lt \"${{#args[@]}}\" ]; do\n  case \"${{args[$i]}}\" in\n    -C|-c) i=$((i+2)) ;;\n    -*) i=$((i+1)) ;;\n    *) break ;;\n  esac\ndone\ncase \"${{args[$i]}}\" in\nworktree|branch|checkout|switch|merge|rebase|fetch|pull|gc|pack-refs)\n  lock=\"${{0%/bin/git}}/git-worktree.lock\"\n  n=0\n  until mkdir \"$lock\" 2>/dev/null; do\n    holder=\"$(cat \"$lock/pid\" 2>/dev/null)\"\n    if [ -n \"$holder\" ] && ! kill -0 \"$holder\" 2>/dev/null; then\n      mv \"$lock\" \"$lock.$$\" 2>/dev/null && rm -rf \"$lock.$$\"\n      continue\n    fi\n    n=$((n+1))\n    if [ \"$n\" -ge 6000 ]; then echo \"conformance git shim: timed out waiting for $lock\" >&2; exit 1; fi\n    sleep 0.01\n  done\n  echo $$ > \"$lock/pid\"\n  \"$real\" \"$@\"\n  rc=$?\n  rm -rf \"$lock\"\n  exit \"$rc\"\n  ;;\nesac\nexec \"$real\" \"$@\"\n",
                git = git.display()
            ),
        ));
        for name in ["osascript", "notify-send"] {
            shims.push((
                name.to_string(),
                format!(
                    "args=\"$*\"\nprintf '%s %s\\n' '{name}' \"${{args//$'\\n'/ }}\" >> \"${{0%/bin/*}}/notifications.log\"\nexit 0\n"
                ),
            ));
        }
        for name in ["claude", "codex", "gh"] {
            shims.push((
                name.to_string(),
                format!(
                    "args=\"$*\"\nprintf '%s %s\\n' '{name}' \"${{args//$'\\n'/ }}\" >> \"${{0%/bin/*}}/shims.log\"\nexit 127\n"
                ),
            ));
        }
        for name in ["pbcopy", "xclip", "xsel", "wl-copy"] {
            shims.push((
                name.to_string(),
                "clip=\"${0%/bin/*}/clipboard\"\ncat > \"$clip.$$\" && mv \"$clip.$$\" \"$clip\"\n"
                    .to_string(),
            ));
        }
        for (name, body) in shims {
            let path = format!("{}/{name}", self.bin_dir);
            self.link_shared_script(&path, &format!("#!/bin/bash\n{body}"));
        }
        if let Err(e) = std::os::unix::fs::symlink(bin, &self.sakusen) {
            setup_fail(&format!("link binary: {e}"));
        }
        // The harness's own git commands take the same lock as the daemon's.
        (
            format!("{}/git", self.bin_dir),
            real_tmux.to_string_lossy().into_owned(),
        )
    }

    /// Symlinks `path` to a script shared by all tests. macOS assesses every
    /// newly written executable on first exec, one at a time and at about 180 ms
    /// each, which would otherwise cap the whole suite at a few tests per second.
    /// The link keeps the sandbox path in the process's command line for sweeps.
    fn link_shared_script(&self, path: &str, body: &str) {
        let target = shared_script(path.rsplit('/').next().unwrap_or("script"), body)
            .unwrap_or_else(|e| setup_fail(&format!("write shared script for {path}: {e}")));
        if let Err(e) = std::os::unix::fs::symlink(&target, path) {
            setup_fail(&format!("link {path}: {e}"));
        }
    }

    /// Never reads the caller's environment: the suite can run inside a
    /// Sakusen step whose SAKUSEN_* and TMUX values must not reach the sandbox.
    fn build_env(&mut self, tmux_dir: &str, extra: HashMap<String, String>) {
        let mut path = vec![self.bin_dir.clone()];
        let mut seen: HashSet<String> = path.iter().cloned().collect();
        for name in ["git", "bash", "sh"] {
            let dir = resolved_dir(name);
            if seen.insert(dir.clone()) {
                path.push(dir);
            }
        }
        path.push("/usr/bin".to_string());
        path.push("/bin".to_string());
        let lang = if cfg!(target_os = "macos") {
            "en_US.UTF-8"
        } else {
            "C.UTF-8"
        };
        let mut env: Vec<(String, String)> = [
            ("PATH", path.join(":")),
            ("HOME", self.home.clone()),
            ("XDG_CONFIG_HOME", self.home.clone()),
            ("TMUX_TMPDIR", tmux_dir.to_string()),
            ("TERM", "xterm".to_string()),
            ("LANG", lang.to_string()),
            ("TZ", "UTC".to_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
            ("CONF_RESPONSES_DIR", self.responses_dir.clone()),
            ("CONF_LOG", self.stub_log.clone()),
            ("CONF_PROMPT_CAPTURE_DIR", self.prompt_dir.clone()),
            ("CONF_BIN", self.sakusen.clone()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        env.extend(extra);
        *self.env.lock().unwrap() = env;
    }

    fn init_repo(&self, dir: &str) {
        self.must_git_in(dir, &["init", "-b", "main"]);
        self.must_git_in(
            dir,
            &["config", "user.email", "conformance@example.invalid"],
        );
        self.must_git_in(dir, &["config", "user.name", "Conformance"]);
        self.write_at(&format!("{dir}/.gitkeep"), "");
        self.write_at(&format!("{dir}/.gitignore"), ".sakusen/\n");
        self.must_git_in(dir, &["add", ".gitkeep", ".gitignore"]);
        self.must_git_in(dir, &["commit", "-m", "initial"]);
    }

    pub(crate) fn write_at(&self, path: &str, body: &str) {
        if let Some(parent) = Path::new(path).parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            setup_fail(&format!("mkdir for {path}: {e}"));
        }
        // A test replacing a shim gets its own file, not a write into the shared script.
        let replaced_shim = (path == self.stub_path
            || path.starts_with(&format!("{}/", self.bin_dir)))
            && fs::remove_file(path).is_ok();
        if let Err(e) = fs::write(path, body) {
            setup_fail(&format!("write {path}: {e}"));
        }
        if replaced_shim {
            self.make_executable(path);
        }
    }

    /// Writes and commits the project's `.sakusen.yml`.
    pub fn write_config(&self, yaml: &str) {
        self.write_at(&format!("{}/.sakusen.yml", self.project_dir), yaml);
        self.must_git(&["add", ".sakusen.yml"]);
        self.must_git(&["commit", "-m", "add .sakusen.yml"]);
    }

    /// Writes the user-level configuration file.
    pub fn write_global_config(&self, yaml: &str) {
        self.write_at(&format!("{}/sakusen/config.yaml", self.home), yaml);
    }

    /// Writes a file relative to the project, or at an absolute path. It does
    /// not commit.
    pub fn write_file(&self, rel: &str, body: &str) {
        let path = if rel.starts_with('/') {
            rel.to_string()
        } else {
            format!("{}/{rel}", self.project_dir)
        };
        self.write_at(&path, body);
    }

    /// Creates another git repo with a committed `.sakusen.yml` and returns its
    /// path.
    pub fn add_project(&self, yaml: &str) -> String {
        let n = self.projects.fetch_add(1, Ordering::SeqCst) + 1;
        let dir = format!("{}/projects/p{n}", self.root);
        if let Err(e) = fs::create_dir_all(&dir) {
            setup_fail(&format!("mkdir {dir}: {e}"));
        }
        self.init_repo(&dir);
        self.write_at(&format!("{dir}/.sakusen.yml"), yaml);
        self.must_git_in(&dir, &["add", ".sakusen.yml"]);
        self.must_git_in(&dir, &["commit", "-m", "add .sakusen.yml"]);
        dir
    }

    /// Permits the binary to call the named shim (`claude`, `codex`, `gh`).
    pub fn allow_agent_shim(&self, name: &str) {
        self.allowed.lock().unwrap().insert(name.to_string());
    }

    fn env_with(&self, extra: &[(String, String)]) -> Vec<(String, String)> {
        let mut env = self.env.lock().unwrap().clone();
        env.extend_from_slice(extra);
        env
    }

    fn spec_output(&self, spec: RunSpec) -> Output {
        process::run(spec, COMMAND_TIMEOUT)
    }

    fn sakusen_spec<'a>(
        &'a self,
        dir: &str,
        stdin: Option<&'a str>,
        env: Vec<(String, String)>,
        args: &[&str],
    ) -> RunSpec<'a> {
        RunSpec {
            bin: self.sakusen.clone(),
            dir: dir.to_string(),
            stdin,
            env: self.env_with(&env),
            args: args.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// Runs the CLI in the project directory.
    pub fn sakusen(&self, args: &[&str]) -> Output {
        self.spec_output(self.sakusen_spec(&self.project_dir, None, Vec::new(), args))
    }

    /// Runs the CLI in `dir`.
    pub fn sakusen_in(&self, dir: impl AsRef<Path>, args: &[&str]) -> Output {
        let dir = dir.as_ref().to_string_lossy().into_owned();
        self.spec_output(self.sakusen_spec(&dir, None, Vec::new(), args))
    }

    /// Runs the CLI in the project directory with extra environment.
    pub fn sakusen_env<I, K, V>(&self, env: I, args: &[&str]) -> Output
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let env = env
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect::<Vec<_>>();
        self.spec_output(self.sakusen_spec(&self.project_dir, None, env, args))
    }

    /// Runs the CLI in the project directory feeding it stdin.
    pub fn sakusen_stdin(&self, stdin: &str, args: &[&str]) -> Output {
        self.spec_output(self.sakusen_spec(&self.project_dir, Some(stdin), Vec::new(), args))
    }

    /// Returns stdout and fails as a setup failure on a nonzero exit.
    pub fn must_sakusen(&self, args: &[&str]) -> String {
        let out = self.sakusen(args);
        if out.code != 0 {
            setup_fail(&format!(
                "sakusen {args:?}: exit {}\nstdout: {}\nstderr: {}",
                out.code, out.stdout, out.stderr
            ));
        }
        out.stdout
    }

    /// Runs the CLI with `--json` and decodes the output. Fails as an assertion
    /// when the command fails or the output is not JSON.
    pub fn sakusen_json(&self, args: &[&str]) -> Value {
        let mut full: Vec<&str> = args.to_vec();
        full.push("--json");
        let out = self.sakusen(&full);
        if out.code != 0 {
            self.fatal(format!(
                "sakusen {full:?}: exit {}\nstdout: {}\nstderr: {}",
                out.code, out.stdout, out.stderr
            ));
        }
        match serde_json::from_str(&out.stdout) {
            Ok(value) => value,
            Err(e) => self.fatal(format!(
                "sakusen {full:?}: decode JSON: {e}\nraw: {}",
                out.stdout
            )),
        }
    }

    /// Returns `tasks <id> --json`.
    pub fn task(&self, id: impl Display) -> Value {
        self.sakusen_json(&["tasks", &id_string(id)])
    }

    fn task_status(&self, id: &str) -> String {
        let out = self.sakusen(&["tasks", id, "--json"]);
        if out.code != 0 {
            return String::new();
        }
        serde_json::from_str::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v["status"].as_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// Waits for the task to reach `status`.
    pub fn wait_status(&self, id: impl Display, status: &str) {
        self.wait_status_in(id, status, DEFAULT_WAIT);
    }

    /// Waits up to `d` for the task to reach `status`.
    pub fn wait_status_in(&self, id: impl Display, status: &str, d: Duration) {
        let id = id_string(id);
        let mut last = String::new();
        let reached = self.poll(d, || {
            last = self.task_status(&id);
            last == status
        });
        if !reached {
            self.dump_logs();
            let error = self.task(&id)["error_message"].clone();
            self.fatal(format!(
                "task {id}: status {last:?} after {d:?}, want {status:?} (error_message: {error})"
            ));
        }
    }

    /// Returns the task's stored context for `step`.
    pub fn step_context(&self, id: impl Display, step: &str) -> String {
        let id = id_string(id);
        let out = self.sakusen(&["step-context", &id, "--step", step]);
        if out.code != 0 {
            self.fatal(format!(
                "step-context {id} --step {step}: exit {}\nstderr: {}",
                out.code, out.stderr
            ));
        }
        out.stdout
    }

    pub(crate) fn poll(&self, d: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + d;
        loop {
            if cond() {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// Waits up to `d` for `cond` to become true.
    pub fn eventually(&self, d: Duration, what: &str, cond: impl FnMut() -> bool) {
        if !self.poll(d, cond) {
            self.dump_logs();
            self.fatal(format!("eventually({what}): timed out after {d:?}"));
        }
    }

    /// Requires `cond` to stay true for `d`, which may not exceed 2 s.
    pub fn consistently(&self, d: Duration, what: &str, mut cond: impl FnMut() -> bool) {
        if d > MAX_CONSISTENTLY {
            setup_fail(&format!(
                "consistently({what}): {d:?} exceeds the {MAX_CONSISTENTLY:?} limit"
            ));
        }
        let deadline = Instant::now() + d;
        loop {
            if !cond() {
                self.fatal(format!("consistently({what}): condition became false"));
            }
            if Instant::now() > deadline {
                return;
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// Runs git in the project directory.
    pub fn git(&self, args: &[&str]) -> Output {
        self.git_in(&self.project_dir, args)
    }

    /// Runs git in `dir`.
    pub fn git_in(&self, dir: impl AsRef<Path>, args: &[&str]) -> Output {
        self.spec_output(RunSpec {
            bin: self.git_bin.clone(),
            dir: dir.as_ref().to_string_lossy().into_owned(),
            stdin: None,
            env: self.env_with(&[]),
            args: args.iter().map(|s| s.to_string()).collect(),
        })
    }

    /// Runs git in the project directory and returns stdout.
    pub fn must_git(&self, args: &[&str]) -> String {
        self.must_git_in(&self.project_dir, args)
    }

    /// Runs git in `dir` and returns stdout.
    pub fn must_git_in(&self, dir: impl AsRef<Path>, args: &[&str]) -> String {
        let dir = dir.as_ref().to_string_lossy().into_owned();
        let out = self.git_in(&dir, args);
        if out.code != 0 {
            setup_fail(&format!(
                "git {args:?} in {dir}: exit {}\nstderr: {}",
                out.code, out.stderr
            ));
        }
        out.stdout
    }

    /// Checks that main moved past the two setup commits and that the task's
    /// branch, when it still exists, is an ancestor of main.
    pub fn assert_merged(&self, id: impl Display) {
        let id = id_string(id);
        let log = self.must_git(&["log", "main", "--oneline"]);
        let log = log.trim();
        let n = log.lines().count();
        if n < 3 {
            self.errorf(format!(
                "task {id}: main has {n} commits, want at least 3 (setup + task):\n{log}"
            ));
        }
        let task = self.task(&id);
        let Some(branch) = task["branch"].as_str().filter(|b| !b.is_empty()) else {
            return;
        };
        let branch_ref = format!("refs/heads/{branch}");
        if self
            .git(&["rev-parse", "--verify", "--quiet", &branch_ref])
            .code
            != 0
        {
            return;
        }
        let out = self.git(&["merge-base", "--is-ancestor", &branch_ref, "main"]);
        if out.code != 0 {
            self.errorf(format!(
                "task {id}: branch {branch} is not merged into main: {}",
                out.stderr
            ));
        }
    }

    /// Runs tmux against the test's private server.
    pub fn tmux(&self, args: &[&str]) -> Output {
        self.spec_output(RunSpec {
            bin: format!("{}/tmux", self.bin_dir),
            dir: self.project_dir.clone(),
            stdin: None,
            env: self.env_with(&[]),
            args: args.iter().map(|s| s.to_string()).collect(),
        })
    }

    /// Lists session names on the private server.
    pub fn tmux_sessions(&self) -> Vec<String> {
        let out = self.tmux(&["list-sessions", "-F", "#{session_name}"]);
        if out.code != 0 {
            return Vec::new();
        }
        out.stdout.split_whitespace().map(str::to_string).collect()
    }

    /// Returns one `<program> <args>` line per desktop notification.
    pub fn notifications(&self) -> Vec<String> {
        read_lines(&self.notify_log)
    }

    pub(crate) fn dump_logs(&self) {
        for path in [&self.daemon_log, &self.stub_log] {
            let Ok(data) = fs::read(path) else { continue };
            let tail = data.len().saturating_sub(8192);
            eprintln!(
                "{}:\n{}",
                Path::new(path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
                String::from_utf8_lossy(&data[tail..])
            );
        }
    }
}

impl Default for H {
    fn default() -> Self {
        H::new()
    }
}

pub(crate) fn read_lines(path: &str) -> Vec<String> {
    let Ok(data) = fs::read_to_string(path) else {
        return Vec::new();
    };
    if data.is_empty() {
        return Vec::new();
    }
    data.trim_end_matches('\n')
        .split('\n')
        .map(str::to_string)
        .collect()
}

/// A one-step headless workflow driven by the stub agent.
pub fn simple_workflow_yaml(h: &H) -> String {
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: \"{}\"\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: merge\nworkflows:\n  - name: simple\n    steps:\n      - name: implementing\n        prompt: \"Implement the task\"\n",
        h.stub_path
    )
}
