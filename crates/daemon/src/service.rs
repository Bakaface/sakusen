//! The user service under launchd (macOS) or systemd (Linux): install,
//! uninstall and the status line of `daemon status`.

use domain::text::os_error;
use domain::instance::{self, Env};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a service-manager query may take.
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

/// What `daemon status` knows about the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Not macOS or Linux: no service line.
    Unsupported,
    /// The service manager could not be set up.
    Unknown(String),
    Known {
        kind: &'static str,
        path: PathBuf,
        /// The definition file exists.
        installed: bool,
        /// The service manager reports the job loaded or active.
        loaded: bool,
    },
}

impl Status {
    /// The service line, or `None` on an unsupported system.
    pub fn line(&self) -> Option<String> {
        match self {
            Status::Unsupported => None,
            Status::Unknown(err) => Some(format!("Service: unknown ({err})")),
            Status::Known {
                installed: false,
                loaded: false,
                ..
            } => Some("Service: not installed".to_string()),
            Status::Known {
                kind,
                path,
                installed,
                loaded,
            } => Some(format!(
                "Service: {kind} {} ({}, {})",
                path.display(),
                if *installed { "installed" } else { "file missing" },
                if *loaded { "loaded" } else { "not loaded" },
            )),
        }
    }
}

/// The error when `$HOME` is unset.
const NO_HOME: &str = "$HOME is not defined";

/// Held service text: every user-visible service string lives here.
mod text {
    pub const UNSUPPORTED: &str =
        "service install is supported on macOS (launchd) and Linux (systemd) only";
    pub const EMPTY_PATH: &str =
        "PATH is empty; run install from a shell with the PATH your agents need";
    pub const RUNNING_OUTSIDE: &str = "Warning: a daemon is already running outside the service. The service instance will keep retrying and take over once it stops; run 'sakusen daemon stop'.";
    pub const SECRETS: &str = "Secrets are not captured; agents must get them from your environment (see \"Running supervised\" in the README).";
    pub const NOT_INSTALLED: &str = "Service not installed";
}

/// A failed install or uninstall. The text is held.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("{}", text::UNSUPPORTED)]
    Unsupported,
    #[error("{0}")]
    Home(&'static str),
    #[error("{}", text::EMPTY_PATH)]
    EmptyPath,
    #[error("cannot determine the current user id")]
    Uid,
    /// A step outside the service manager, such as writing the definition.
    #[error("{0}")]
    Step(String),
    /// A service-manager command failed: `<cmd> <args>: <exit error>[:
    /// <output>]`.
    #[error("{0}")]
    Command(String),
}

/// One variable captured into the service definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVar {
    pub name: &'static str,
    pub value: String,
}

/// What the service runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub executable: String,
    pub log_path: String,
    pub working_dir: String,
    pub env: Vec<EnvVar>,
}

impl Spec {
    /// Captures `PATH`, `HOME` and a non-empty `XDG_CONFIG_HOME`, and no
    /// other variable.
    pub fn new(
        executable: &Path,
        env: &Env,
        path_var: &str,
        xdg_config_home: &str,
    ) -> Result<Spec, ServiceError> {
        let home = env
            .home()
            .ok_or(ServiceError::Home(NO_HOME))?
            .display()
            .to_string();
        if path_var.is_empty() {
            return Err(ServiceError::EmptyPath);
        }
        let mut vars = vec![
            EnvVar {
                name: "PATH",
                value: path_var.to_string(),
            },
            EnvVar {
                name: "HOME",
                value: home.clone(),
            },
        ];
        if !xdg_config_home.is_empty() {
            vars.push(EnvVar {
                name: "XDG_CONFIG_HOME",
                value: xdg_config_home.to_string(),
            });
        }
        Ok(Spec {
            executable: executable.display().to_string(),
            log_path: instance::daemon_log_path(env).display().to_string(),
            working_dir: home,
            env: vars,
        })
    }
}

/// launchd's minimum restart interval, in seconds.
const LAUNCHD_THROTTLE_INTERVAL: u32 = 10;
/// Longer than the daemon's 30-second agent grace period.
const LAUNCHD_EXIT_TIMEOUT: u32 = 60;

/// The LaunchAgent property list.
pub fn launchd_plist(spec: &Spec) -> String {
    let mut b = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
    );
    let key = |b: &mut String, k: &str| b.push_str(&format!("\t<key>{}</key>\n", xml_escape(k)));
    let string = |b: &mut String, indent: &str, v: &str| {
        b.push_str(&format!("{indent}<string>{}</string>\n", xml_escape(v)));
    };
    key(&mut b, "Label");
    string(&mut b, "\t", &instance::launchd_label());
    key(&mut b, "ProgramArguments");
    b.push_str("\t<array>\n");
    for arg in [spec.executable.as_str(), "daemon", "start"] {
        string(&mut b, "\t\t", arg);
    }
    b.push_str("\t</array>\n");
    key(&mut b, "RunAtLoad");
    b.push_str("\t<true/>\n");
    key(&mut b, "KeepAlive");
    b.push_str("\t<true/>\n");
    key(&mut b, "ThrottleInterval");
    b.push_str(&format!("\t<integer>{LAUNCHD_THROTTLE_INTERVAL}</integer>\n"));
    key(&mut b, "ExitTimeOut");
    b.push_str(&format!("\t<integer>{LAUNCHD_EXIT_TIMEOUT}</integer>\n"));
    key(&mut b, "StandardOutPath");
    string(&mut b, "\t", &spec.log_path);
    key(&mut b, "StandardErrorPath");
    string(&mut b, "\t", &spec.log_path);
    key(&mut b, "WorkingDirectory");
    string(&mut b, "\t", &spec.working_dir);
    key(&mut b, "EnvironmentVariables");
    b.push_str("\t<dict>\n");
    for var in &spec.env {
        b.push_str(&format!("\t\t<key>{}</key>\n", xml_escape(var.name)));
        string(&mut b, "\t\t", &var.value);
    }
    b.push_str("\t</dict>\n</dict>\n</plist>\n");
    b
}

/// XML text escaping: quotes, `&`, `<`, `>`, tab, newline and carriage
/// return become character references, and a character outside the XML
/// `Char` production becomes U+FFFD.
fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c if is_xml_char(c) => out.push(c),
            _ => out.push('\u{FFFD}'),
        }
    }
    out
}

/// The XML 1.0 `Char` production.
fn is_xml_char(c: char) -> bool {
    matches!(c as u32, 0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

/// The systemd user unit.
pub fn systemd_unit(spec: &Spec) -> String {
    let mut b = String::from("[Unit]\nDescription=Sakusen daemon\n\n[Service]\nType=simple\n");
    b.push_str(&format!("ExecStart={} daemon start\n", systemd_quote(&spec.executable)));
    b.push_str(&format!("WorkingDirectory={}\n", systemd_escape(&spec.working_dir)));
    for var in &spec.env {
        b.push_str(&format!(
            "Environment={}\n",
            systemd_quote(&format!("{}={}", var.name, var.value))
        ));
    }
    b.push_str("Restart=always\nRestartSec=10\nKillMode=process\nTimeoutStopSec=60\n");
    b.push_str(&format!("StandardOutput=append:{}\n", systemd_escape(&spec.log_path)));
    b.push_str(&format!("StandardError=append:{}\n", systemd_escape(&spec.log_path)));
    b.push_str("\n[Install]\nWantedBy=default.target\n");
    b
}

fn systemd_escape(s: &str) -> String {
    s.replace('%', "%%")
}

fn systemd_quote(s: &str) -> String {
    let s = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", systemd_escape(&s))
}

/// Runs a service-manager command; a failure names the command, its exit
/// status and its combined output.
async fn run_command(program: &str, args: &[&str]) -> Result<(), ServiceError> {
    let command = format!("{program} {}", args.join(" "));
    let out = match exec::process::run(program, args, QUERY_TIMEOUT).await {
        Ok(out) => out,
        Err(exec::process::HelperError::Spawn { source, .. }) if source.kind() == ErrorKind::NotFound => {
            return Err(ServiceError::Command(format!(
                "{command}: exec: {}: executable file not found in $PATH",
                domain::text::quote(program)
            )));
        }
        Err(e) => return Err(ServiceError::Command(format!("{command}: {e}"))),
    };
    if out.status.success() {
        return Ok(());
    }
    let status = match out.status.code() {
        Some(code) => format!("exit status {code}"),
        None => "signal: killed".to_string(),
    };
    let mut combined = out.stdout;
    combined.extend(out.stderr);
    let output = String::from_utf8_lossy(&combined).trim().to_string();
    Err(ServiceError::Command(if output.is_empty() {
        format!("{command}: {status}")
    } else {
        format!("{command}: {status}: {output}")
    }))
}

/// Writes a definition, creating it with mode 0644 and its directory with
/// 0755.
async fn write_definition(path: &Path, content: &str) -> io::Result<()> {
    use tokio::io::AsyncWriteExt;
    if let Some(dir) = path.parent() {
        tokio::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(dir)
            .await?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(path)
        .await?;
    file.write_all(content.as_bytes()).await?;
    file.flush().await
}

/// Removes `path`, reporting whether a file was there.
async fn remove_definition(path: &Path) -> io::Result<bool> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether a daemon accepts connections on `socket` within one second.
async fn daemon_answers(socket: &Path) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(1), tokio::net::UnixStream::connect(socket)).await,
        Ok(Ok(_))
    )
}

fn step_error(what: &str, path: &Path, e: &io::Error) -> ServiceError {
    ServiceError::Step(format!("{what}: open {}: {}", path.display(), os_error(e)))
}

/// `sakusen daemon install`.
pub async fn install(env: &Env, spec: &Spec, out: &mut dyn Write) -> Result<(), ServiceError> {
    let log_dir = instance::data_dir(env);
    tokio::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(&log_dir)
        .await
        .map_err(|e| {
            ServiceError::Step(format!(
                "create log directory: mkdir {}: {}",
                log_dir.display(),
                os_error(&e)
            ))
        })?;
    let socket = instance::socket_path(env);
    let path = if cfg!(target_os = "macos") {
        let path = instance::launchd_plist_path(env).ok_or(ServiceError::Home(NO_HOME))?;
        let uid = current_uid().ok_or(ServiceError::Uid)?;
        let domain = format!("gui/{uid}");
        let target = format!("{domain}/{}", instance::launchd_label());
        write_definition(&path, &launchd_plist(spec))
            .await
            .map_err(|e| step_error("write plist", &path, &e))?;
        // A loaded job keeps its old definition until booted out.
        let was_loaded = succeeds("launchctl", &["print", &target]).await;
        if was_loaded {
            run_command("launchctl", &["bootout", &target]).await?;
        }
        // Clears a disable left by an earlier `launchctl disable`.
        run_command("launchctl", &["enable", &target]).await?;
        if !was_loaded && daemon_answers(&socket).await {
            writeln!(out, "{}", text::RUNNING_OUTSIDE).map_err(|e| ServiceError::Step(e.to_string()))?;
        }
        let path_text = path.display().to_string();
        run_command("launchctl", &["bootstrap", &domain, &path_text]).await?;
        path
    } else if cfg!(target_os = "linux") {
        let path = instance::systemd_unit_path(env).ok_or(ServiceError::Home(NO_HOME))?;
        let unit = instance::systemd_unit_name();
        write_definition(&path, &systemd_unit(spec))
            .await
            .map_err(|e| step_error("write unit", &path, &e))?;
        run_command("systemctl", &["--user", "daemon-reload"]).await?;
        run_command("systemctl", &["--user", "enable", &unit]).await?;
        let active = succeeds("systemctl", &["--user", "is-active", "--quiet", &unit]).await;
        if !active && daemon_answers(&socket).await {
            writeln!(out, "{}", text::RUNNING_OUTSIDE).map_err(|e| ServiceError::Step(e.to_string()))?;
        }
        // restart starts a stopped unit and picks up a rewritten one.
        run_command("systemctl", &["--user", "restart", &unit]).await?;
        path
    } else {
        return Err(ServiceError::Unsupported);
    };
    let printed = writeln!(out, "Installed {}", path.display())
        .and_then(|()| writeln!(out, "Logs: {}", spec.log_path))
        .and_then(|()| writeln!(out, "{}", text::SECRETS));
    printed.map_err(|e| ServiceError::Step(e.to_string()))
}

/// `sakusen daemon uninstall`.
pub async fn uninstall(env: &Env, out: &mut dyn Write) -> Result<(), ServiceError> {
    let lines = if cfg!(target_os = "macos") {
        let path = instance::launchd_plist_path(env).ok_or(ServiceError::Home(NO_HOME))?;
        let uid = current_uid().ok_or(ServiceError::Uid)?;
        let target = format!("gui/{uid}/{}", instance::launchd_label());
        let loaded = succeeds("launchctl", &["print", &target]).await;
        if loaded {
            run_command("launchctl", &["bootout", &target]).await?;
        }
        let removed = remove_definition(&path).await.map_err(|e| {
            ServiceError::Step(format!("remove plist: remove {}: {}", path.display(), os_error(&e)))
        })?;
        let mut lines = Vec::new();
        if loaded {
            lines.push(format!("Unloaded {target}"));
        }
        if removed {
            lines.push(format!("Removed {}", path.display()));
        }
        if lines.is_empty() {
            lines.push(text::NOT_INSTALLED.to_string());
        }
        lines
    } else if cfg!(target_os = "linux") {
        let path = instance::systemd_unit_path(env).ok_or(ServiceError::Home(NO_HOME))?;
        let unit = instance::systemd_unit_name();
        if !is_file(&path).await {
            vec![text::NOT_INSTALLED.to_string()]
        } else {
            run_command("systemctl", &["--user", "disable", "--now", &unit]).await?;
            remove_definition(&path).await.map_err(|e| {
                ServiceError::Step(format!("remove unit: remove {}: {}", path.display(), os_error(&e)))
            })?;
            run_command("systemctl", &["--user", "daemon-reload"]).await?;
            vec![format!("Stopped {unit} and removed {}", path.display())]
        }
    } else {
        return Err(ServiceError::Unsupported);
    };
    for line in lines {
        writeln!(out, "{line}").map_err(|e| ServiceError::Step(e.to_string()))?;
    }
    Ok(())
}

/// Queries the service definition and the service manager. A
/// failing query counts as not loaded.
pub async fn status(env: &Env) -> Status {
    if cfg!(target_os = "macos") {
        let Some(path) = instance::launchd_plist_path(env) else {
            return Status::Unknown(NO_HOME.to_string());
        };
        let Some(uid) = current_uid() else {
            return Status::Unknown("cannot determine the current user id".to_string());
        };
        let target = format!("gui/{uid}/{}", instance::launchd_label());
        Status::Known {
            kind: "launchd",
            installed: is_file(&path).await,
            path,
            loaded: succeeds("launchctl", &["print", &target]).await,
        }
    } else if cfg!(target_os = "linux") {
        let Some(path) = instance::systemd_unit_path(env) else {
            return Status::Unknown(NO_HOME.to_string());
        };
        let unit = instance::systemd_unit_name();
        Status::Known {
            kind: "systemd",
            installed: is_file(&path).await,
            path,
            loaded: succeeds("systemctl", &["--user", "is-active", "--quiet", &unit]).await,
        }
    } else {
        Status::Unsupported
    }
}

async fn is_file(path: &std::path::Path) -> bool {
    tokio::fs::metadata(path).await.is_ok()
}

async fn succeeds(program: &str, args: &[&str]) -> bool {
    exec::process::run(program, args, QUERY_TIMEOUT)
        .await
        .is_ok_and(|out| out.status.success())
}

/// The real user ID of this process.
fn current_uid() -> Option<u32> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let pid = sysinfo::get_current_pid().ok()?;
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing().with_user(UpdateKind::Always),
    );
    let uid = system.process(pid)?.user_id()?;
    Some(**uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_the_service_line() {
        let known = |installed, loaded| Status::Known {
            kind: "launchd",
            path: PathBuf::from("/p.plist"),
            installed,
            loaded,
        };
        assert_eq!(known(false, false).line().unwrap(), "Service: not installed");
        assert_eq!(
            known(false, true).line().unwrap(),
            "Service: launchd /p.plist (file missing, loaded)"
        );
        assert_eq!(
            known(true, false).line().unwrap(),
            "Service: launchd /p.plist (installed, not loaded)"
        );
        assert_eq!(
            Status::Unknown("x".into()).line().unwrap(),
            "Service: unknown (x)"
        );
        assert_eq!(Status::Unsupported.line(), None);
    }

    fn spec() -> Spec {
        Spec {
            executable: "/bin/sak usen".into(),
            log_path: "/h/50%/daemon.log".into(),
            working_dir: "/h".into(),
            env: vec![
                EnvVar {
                    name: "PATH",
                    value: "/bin:<x>&\"y\"".into(),
                },
                EnvVar {
                    name: "HOME",
                    value: "/h".into(),
                },
            ],
        }
    }

    #[test]
    fn plist_escapes_values() {
        let plist = launchd_plist(&spec());
        assert!(plist.contains("\t\t<key>PATH</key>\n\t\t<string>/bin:&lt;x&gt;&amp;&#34;y&#34;</string>\n"));
        assert!(plist.contains("<key>ExitTimeOut</key>\n\t<integer>60</integer>"));
        assert_eq!(plist, launchd_plist(&spec()));
    }

    #[test]
    fn unit_quotes_values() {
        let unit = systemd_unit(&spec());
        assert!(unit.contains("ExecStart=\"/bin/sak usen\" daemon start\n"));
        assert!(unit.contains("Environment=\"PATH=/bin:<x>&\\\"y\\\"\"\n"));
        assert!(unit.contains("StandardOutput=append:/h/50%%/daemon.log\n"));
    }

    #[tokio::test]
    async fn command_errors_carry_status_and_stderr() {
        let err = run_command("sh", &["-c", "echo boom >&2; exit 5"]).await.unwrap_err();
        assert_eq!(err.to_string(), "sh -c echo boom >&2; exit 5: exit status 5: boom");
        let err = run_command("sh", &["-c", "exit 2"]).await.unwrap_err();
        assert_eq!(err.to_string(), "sh -c exit 2: exit status 2");
    }

    #[test]
    fn finds_the_current_uid() {
        assert!(current_uid().is_some());
    }
}
