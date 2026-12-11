//! MCP stdio bridge over the shared client.
#![forbid(unsafe_code)]

pub mod messages;
mod schema;
mod tools;

use client::Client;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, InitializeResult,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};

/// The server: one daemon connection held for its life.
struct Server {
    client: Client,
    /// `wait_for_task_status` opens its own connection per call.
    socket: std::path::PathBuf,
    /// `validate_workflow` loads project configuration itself.
    env: domain::instance::Env,
}

impl Server {
    /// The tool's outcome; `None` when no advertised tool has that name.
    async fn dispatch(&self, req: CallToolRequestParams) -> Option<tools::Outcome> {
        let args = req.arguments;
        let outcome = match req.name.as_ref() {
            "create_task" => tools::create_task(&self.client, args).await,
            "list_workflows" => tools::list_workflows(&self.client, args).await,
            "list_routines" => tools::list_routines(&self.client, args).await,
            "run_routine" => tools::run_routine(&self.client, args).await,
            "get_task" => tools::get_task(&self.client, args).await,
            "list_tasks" => tools::list_tasks(&self.client, args).await,
            "retry_task" => tools::retry_task(&self.client, args).await,
            "retry_merge" => tools::retry_merge(&self.client, args).await,
            "advance_task" => tools::advance_task(&self.client, args).await,
            "stop_task" => tools::stop_task(&self.client, args).await,
            "continue_task" => tools::continue_task(&self.client, args).await,
            "update_task" => tools::update_task(&self.client, args).await,
            "update_step_output" => tools::update_step_output(&self.client, args).await,
            "fail_step" => tools::fail_step(&self.client, args).await,
            "publish_items" => tools::publish_items(&self.client, args).await,
            "create_track" => tools::create_track(&self.client, args).await,
            "get_track" => tools::get_track(&self.client, args).await,
            "update_track" => tools::update_track(&self.client, args).await,
            "list_tracks" => tools::list_tracks(&self.client, args).await,
            "wait_for_task_status" => tools::wait_for_task_status(&self.socket, args).await,
            "validate_workflow" => tools::validate_workflow(&self.env, args).await,
            _ => return None,
        };
        Some(outcome)
    }
}

impl ServerHandler for Server {
    fn get_info(&self) -> InitializeResult {
        let mut caps = ServerCapabilities::builder().enable_tools().build();
        if let Some(tools) = caps.tools.as_mut() {
            tools.list_changed = Some(false);
        }
        InitializeResult::new(caps).with_server_info(Implementation::new(messages::SERVER_NAME, messages::SERVER_VERSION))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(schema::tools()))
    }

    /// Every failure of an advertised tool is a tool-level error result; only an unknown tool name
    /// is a protocol error.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.clone();
        let Some(outcome) = self.dispatch(request).await else {
            return Err(ErrorData::invalid_params(messages::unknown_tool(&name), None));
        };
        let result = match outcome {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        };
        Ok(result.into())
    }
}

/// Runs the server over stdin and stdout until stdin closes. It never starts the daemon.
pub async fn serve(env: domain::instance::Env) -> Result<(), String> {
    let socket = domain::instance::socket_path(&env);
    let client = Client::connect(&socket)
        .await
        .map_err(|e| messages::daemon_not_reachable(&socket, &e.to_string()))?;
    let served = Server { client, socket, env }.serve(rmcp::transport::stdio()).await;
    let running = match served {
        Ok(running) => running,
        // Stdin closed before a client initialized: the server simply ran until stdin closed.
        Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    running.waiting().await.map_err(|e| e.to_string())?;
    Ok(())
}
