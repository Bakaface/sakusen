//! The socket protocol end to end: a daemon on a temporary data directory
//! and the shared client.

use client::Client;
use domain::instance::{self, Env};
use proto::{ErrorCode, Reply, Request, ServerFrame};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

fn env(dir: &Path) -> Env {
    Env::from_vars(None, Some(dir.as_os_str().to_owned()), dir.to_path_buf())
}

async fn wait_for_socket(socket: &Path) -> bool {
    for _ in 0..200 {
        if UnixStream::connect(socket).await.is_ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

async fn raw_lines(socket: &Path, lines: &[&str], replies: usize) -> std::io::Result<Vec<ServerFrame>> {
    let stream = UnixStream::connect(socket).await?;
    let (read, mut write) = stream.into_split();
    for line in lines {
        write.write_all(format!("{line}\n").as_bytes()).await?;
    }
    let mut reader = BufReader::new(read).lines();
    let mut frames = Vec::new();
    for _ in 0..replies {
        let line = reader.next_line().await?.ok_or(std::io::ErrorKind::UnexpectedEof)?;
        frames.push(serde_json::from_str(&line)?);
    }
    Ok(frames)
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_requests_and_shuts_down() {
    let dir = tempfile::tempdir().unwrap();
    let env = env(dir.path());
    let socket = instance::socket_path(&env);
    let pid_file = instance::pid_path(&env);
    let daemon_env = env.clone();
    let daemon = std::thread::spawn(move || daemon::start(&daemon_env, daemon::Log::to(|_| {})));
    assert!(wait_for_socket(&socket).await, "daemon did not listen on {}", socket.display());
    assert!(pid_file.exists());

    let hello = r#"{"hello":{"protocol":2,"instance":"INSTANCE"}}"#.replace("INSTANCE", instance::INSTANCE);
    let unversioned = r#"{"type":"list_workflows","payload":{"project_path":"/p"}}"#;
    let frames = raw_lines(
        &socket,
        &[
            unversioned,
            unversioned,
            r#"{"id":1,"req":{"type":"shutdown"}}"#,
            &hello,
            "not json",
            r#"{"id":2,"req":{"type":"bogus"}}"#,
        ],
        6,
    )
    .await
    .unwrap();
    let legacy = proto::messages::legacy_client(proto::PROTOCOL, instance::INSTANCE);
    for frame in frames.get(..2).unwrap() {
        assert_eq!(frame, &ServerFrame::legacy_error(legacy.clone()));
    }
    let codes: Vec<_> = frames[2..]
        .iter()
        .map(|f| match f {
            ServerFrame::Err { err, .. } => Some(err.code),
            _ => None,
        })
        .collect();
    assert_eq!(
        codes,
        [
            Some(ErrorCode::Protocol),
            None,
            Some(ErrorCode::InvalidMessage),
            Some(ErrorCode::UnknownType),
        ]
    );
    assert!(pid_file.exists(), "rejected requests did not stop the daemon");

    let client = Client::connect(&socket).await.unwrap();
    let reply = client.request(Request::Shutdown).await.unwrap();
    assert_eq!(reply, Reply::Ok { message: None });
    tokio::task::spawn_blocking(move || daemon.join().unwrap().unwrap())
        .await
        .unwrap();
    assert!(!socket.exists());
    assert!(!pid_file.exists());
    assert!(Client::connect(&socket).await.is_err());
}

/// Create, get and list over the socket, then a restart keeps the task.
#[tokio::test(flavor = "multi_thread")]
async fn creates_gets_and_lists_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let env = env(dir.path());
    let socket = instance::socket_path(&env);
    let project = dir.path().join("proj");
    std::fs::create_dir(&project).unwrap();
    let start = |env: Env| std::thread::spawn(move || daemon::start(&env, daemon::Log::to(|_| {})));

    let daemon = start(env.clone());
    assert!(wait_for_socket(&socket).await, "daemon did not listen on {}", socket.display());
    let client = Client::connect(&socket).await.unwrap();
    let create = |req: proto::CreateTaskRequest| Request::CreateTask(Box::new(req));
    let base = proto::CreateTaskRequest {
        input: "  Do the thing\nsecond line ".into(),
        project_path: project.to_string_lossy().into_owned(),
        not_before: Some("2099-01-01T00:00:00Z".into()),
        ..Default::default()
    };
    let Reply::Task { task } = client.request(create(base.clone())).await.unwrap() else {
        panic!("not a task reply");
    };
    assert_eq!(task.status, "init");
    assert_eq!(task.title, "Do the thing");
    assert_eq!(task.slug, "do-the-thing");
    assert_eq!(task.input, "Do the thing\nsecond line");
    assert_eq!(task.priority, "medium");
    assert!(task.worktree);
    assert_eq!(task.project_name, "proj");

    let err = |req| async {
        match client.request(req).await {
            Err(client::RequestError::Daemon(e)) => e.message,
            other => panic!("want a daemon error, got {other:?}"),
        }
    };
    let no_input = proto::CreateTaskRequest { input: " ".into(), ..base.clone() };
    assert_eq!(err(create(no_input)).await, "input cannot be empty");
    let wf = proto::CreateTaskRequest { workflow: "nope".into(), ..base.clone() };
    assert!(err(create(wf)).await.starts_with("unknown workflow \"nope\" for project "));
    let both = proto::CreateTaskRequest {
        checkout_branch: "a".into(),
        branch_name: "b".into(),
        ..base.clone()
    };
    assert_eq!(err(create(both)).await, "cannot specify both --checkout and --branch");
    assert_eq!(
        err(Request::GetTask { task_id: 99 }).await,
        "failed to get task: sql: no rows in result set"
    );

    let Reply::Task { task: got } = client.request(Request::GetTask { task_id: task.id }).await.unwrap() else {
        panic!("not a task reply");
    };
    assert_eq!(got.status, "pending");
    assert_eq!(got.not_before, task.not_before);
    let list = Request::ListTasks { project_id: 0, project_name: "other".into() };
    assert_eq!(client.request(list).await.unwrap(), Reply::TaskList { tasks: vec![] });

    // Field updates.
    assert_eq!(
        err(Request::UpdatePriority { task_id: task.id, priority: "huge".into() }).await,
        "invalid priority: huge"
    );
    let field = |field: &str, value: &str| Request::UpdateField {
        task_id: task.id,
        field: field.into(),
        value: value.into(),
    };
    assert_eq!(err(field("color", "x")).await, "unknown field: color");
    let Reply::Task { task: renamed } = client.request(field("title", "Renamed")).await.unwrap() else {
        panic!("not a task reply");
    };
    assert_eq!(renamed.title, "Renamed");
    let Reply::Task { task: cleared } = client
        .request(Request::UpdateNotBefore { task_id: task.id, not_before: None })
        .await
        .unwrap()
    else {
        panic!("not a task reply");
    };
    assert_eq!(cleared.not_before, None);
    assert_eq!(
        err(Request::UpdateNotBefore { task_id: 99, not_before: None }).await,
        "not_before can only be changed on a pending task (task #99 is not found)"
    );

    client.request(Request::Shutdown).await.unwrap();
    tokio::task::spawn_blocking(move || daemon.join().unwrap().unwrap()).await.unwrap();

    // The same client reconnects for a read, but never resends a mutation
    // over a broken connection.
    let down = client.request(Request::GetTask { task_id: task.id }).await.unwrap_err().to_string();
    assert!(down.starts_with("send get_task failed: "), "{down}");
    assert!(down.contains("(reconnect also failed: failed to connect to daemon: dial unix "), "{down}");
    let daemon = start(env.clone());
    assert!(wait_for_socket(&socket).await, "daemon did not listen on {}", socket.display());
    let list = Request::ListTasks { project_id: task.project_id, project_name: String::new() };
    let Reply::TaskList { tasks } = client.request(list).await.unwrap() else {
        panic!("not a list reply");
    };
    assert_eq!(tasks.iter().map(|t| t.id).collect::<Vec<_>>(), vec![task.id]);
    client.request(Request::Shutdown).await.unwrap();
    drop(client);
    tokio::task::spawn_blocking(move || daemon.join().unwrap().unwrap()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn creates_tasks_with_a_workflow_overlay() {
    let dir = tempfile::tempdir().unwrap();
    let env = env(dir.path());
    let socket = instance::socket_path(&env);
    let project = dir.path().join("proj");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(
        project.join(".sakusen.yml"),
        "workflows:\n  - name: flow\n    steps:\n      - name: one\n        prompt: p1\n      - name: two\n        prompt: p2\n",
    )
    .unwrap();
    let daemon_env = env.clone();
    let daemon = std::thread::spawn(move || daemon::start(&daemon_env, daemon::Log::to(|_| {})));
    assert!(wait_for_socket(&socket).await, "daemon did not listen on {}", socket.display());
    let client = Client::connect(&socket).await.unwrap();
    let create = |req: proto::CreateTaskRequest| Request::CreateTask(Box::new(req));
    let overlay = "patch:\n  one:\n    prompt_append: extra\n";
    let base = proto::CreateTaskRequest {
        input: "go".into(),
        project_path: project.to_string_lossy().into_owned(),
        not_before: Some("2099-01-01T00:00:00Z".into()),
        workflow: "flow".into(),
        workflow_overlay: overlay.into(),
        ..Default::default()
    };
    let task = |reply| match reply {
        Ok(Reply::Task { task }) => task,
        other => panic!("not a task reply: {other:?}"),
    };
    let err = |req| async {
        match client.request(req).await {
            Err(client::RequestError::Daemon(e)) => e.message,
            other => panic!("want a daemon error, got {other:?}"),
        }
    };

    let created = task(client.request(create(base.clone())).await);
    assert_eq!((created.workflow.as_str(), created.workflow_overlay.as_str()), ("flow", overlay));
    let got = task(client.request(Request::GetTask { task_id: created.id }).await);
    assert_eq!(got.workflow_overlay, overlay);
    let list = Request::ListTasks { project_id: 0, project_name: String::new() };
    let Reply::TaskList { tasks } = client.request(list).await.unwrap() else {
        panic!("not a task list");
    };
    assert_eq!(tasks.iter().find(|t| t.id == created.id).map(|t| t.workflow_overlay.as_str()), Some(overlay));

    let yaml = proto::CreateTaskRequest {
        workflow: String::new(),
        workflow_yaml: "name: x\nsteps:\n  - name: a\n    prompt: a\n".into(),
        ..base.clone()
    };
    assert_eq!(err(create(yaml)).await, "workflow_overlay and workflow_yaml are mutually exclusive");
    let tmux = proto::CreateTaskRequest { tmux_direct: true, ..base.clone() };
    assert_eq!(err(create(tmux)).await, "workflow_overlay and tmux_direct are mutually exclusive");
    let unknown = proto::CreateTaskRequest { workflow_overlay: "patch:\n  nope:\n    prompt: x\n".into(), ..base.clone() };
    assert_eq!(
        err(create(unknown)).await,
        "workflow_overlay: patch names step \"nope\", which workflow \"flow\" does not have"
    );

    // The project default workflow takes the overlay too.
    let default = task(client.request(create(proto::CreateTaskRequest { workflow: String::new(), ..base.clone() })).await);
    assert_eq!((default.workflow.as_str(), default.workflow_overlay.as_str()), ("", overlay));
    let plain = task(client.request(create(proto::CreateTaskRequest { workflow_overlay: String::new(), ..base.clone() })).await);
    assert_eq!(plain.workflow_overlay, "");
    // A whitespace-only overlay counts as none.
    let blank = proto::CreateTaskRequest { workflow_overlay: "  \n".into(), tmux_direct: true, ..base.clone() };
    assert_eq!(task(client.request(create(blank)).await).workflow_overlay, "");

    // A track's default workflow takes the overlay too.
    let track = proto::CreateTrackRequest {
        name: "lane".into(),
        workflow: "flow".into(),
        project_path: base.project_path.clone(),
        ..Default::default()
    };
    client.request(Request::CreateTrack(Box::new(track))).await.unwrap();
    let on_track = proto::CreateTaskRequest { workflow: String::new(), track: "lane".into(), ..base.clone() };
    let on_track = task(client.request(create(on_track)).await);
    assert_eq!((on_track.workflow.as_str(), on_track.workflow_overlay.as_str()), ("flow", overlay));

    // With no workflow to apply to, as when the config does not load, the
    // overlay is rejected.
    std::fs::write(project.join(".sakusen.yml"), "workflows: [\n").unwrap();
    let none = proto::CreateTaskRequest { workflow: String::new(), ..base.clone() };
    assert_eq!(err(create(none)).await, "workflow_overlay needs a named workflow to apply to");

    client.request(Request::Shutdown).await.unwrap();
    tokio::task::spawn_blocking(move || daemon.join().unwrap().unwrap()).await.unwrap();
}
