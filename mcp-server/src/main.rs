//! MCP stdio server. Logs go to stderr; stdout is the protocol.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use mcp_server::App;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::transport::stdio;
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData, ServerHandler, ServiceExt};
use secrecy::SecretString;

const PASSWORD_ENV: &str = "GSSH_VAULT_PASSWORD";

#[derive(Clone)]
struct Mcp {
    app: Arc<App>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ExecArgs {
    /// Saved host id (UUID) or its unique label.
    host: String,
    /// One remote command. Not an interactive shell.
    command: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct ForwardArgs {
    /// Saved host id (UUID) or its unique label.
    host: String,
    /// Port to listen on locally.
    local_port: u16,
    /// Host the remote SSH server connects to, often 127.0.0.1 on that machine.
    remote_host: String,
    remote_port: u16,
    /// Loopback bind address. Defaults to 127.0.0.1.
    #[serde(default)]
    bind_address: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct StopArgs {
    /// `forward_id` returned by `start_forward`.
    forward_id: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct HostArg {
    /// Saved host id (UUID) or its unique label.
    host: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct OpenTerminalArgs {
    /// Connection id or host. Defaults to the selected connection.
    #[serde(default)]
    connection: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct SwitchArgs {
    /// Connection id or host.
    #[serde(default)]
    connection: Option<String>,
    /// Terminal id from list_sessions.
    #[serde(default)]
    terminal: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct CloseTerminalArgs {
    /// Terminal id from list_sessions.
    terminal: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct TerminalRunArgs {
    /// Command to type into the selected terminal.
    command: String,
    /// Connection id or host. Defaults to the selected connection.
    #[serde(default)]
    connection: Option<String>,
    /// Terminal id. Defaults to the selected terminal.
    #[serde(default)]
    terminal: Option<String>,
}

#[tool_router]
impl Mcp {
    #[tool(
        description = "List saved hosts from the vault connections folder. Passwords, keys, and notes are omitted."
    )]
    async fn list_hosts(&self) -> Result<CallToolResult, ErrorData> {
        let result = self.app.list_hosts();
        audit("list_hosts", None, "", &result);
        Ok(tool_text(result))
    }

    #[tool(
        description = "Run one remote command on a saved host, including its jump hosts, and return stdout, stderr, and the exit code. Not an interactive shell."
    )]
    async fn ssh_exec(
        &self,
        Parameters(args): Parameters<ExecArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.app.exec(&args.host, &args.command).await;
        audit("ssh_exec", Some(&args.host), &args.command, &result);
        Ok(tool_text(result))
    }

    #[tool(
        description = "Open a local port forward (-L) to a saved host. The bind address must be loopback. Returns forward_id."
    )]
    async fn start_forward(
        &self,
        Parameters(args): Parameters<ForwardArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let request = forward_request(&args);
        let result = self
            .app
            .start_forward(
                &args.host,
                args.local_port,
                &args.remote_host,
                args.remote_port,
                args.bind_address.as_deref(),
            )
            .await;
        audit("start_forward", Some(&args.host), &request, &result);
        Ok(tool_text(result))
    }

    #[tool(description = "Stop a local forward started by start_forward.")]
    async fn stop_forward(
        &self,
        Parameters(args): Parameters<StopArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.app.stop_forward(&args.forward_id).await;
        audit("stop_forward", None, &args.forward_id, &result);
        Ok(tool_text(result))
    }

    #[tool(
        description = "List open connections and their terminals, including the current selection and dead sessions."
    )]
    async fn list_sessions(&self) -> Result<CallToolResult, ErrorData> {
        let result = self.app.list_sessions();
        audit("list_sessions", None, "", &result);
        Ok(tool_text(result))
    }

    #[tool(
        description = "Open a saved host as a connection and a terminal. Reuses a live connection."
    )]
    async fn open_connection(
        &self,
        Parameters(args): Parameters<HostArg>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.app.open_connection(&args.host).await;
        audit("open_connection", Some(&args.host), "", &result);
        Ok(tool_text(result))
    }

    #[tool(description = "Open another terminal on a connection.")]
    async fn open_terminal(
        &self,
        Parameters(args): Parameters<OpenTerminalArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.app.open_terminal(args.connection.as_deref()).await;
        audit("open_terminal", args.connection.as_deref(), "", &result);
        Ok(tool_text(result))
    }

    #[tool(description = "Select the connection and terminal later terminal_run calls use.")]
    async fn switch_session(
        &self,
        Parameters(args): Parameters<SwitchArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self
            .app
            .switch_session(args.connection.as_deref(), args.terminal.as_deref());
        audit(
            "switch_session",
            args.connection.as_deref(),
            args.terminal.as_deref().unwrap_or(""),
            &result,
        );
        Ok(tool_text(result))
    }

    #[tool(description = "Close one terminal. The connection stays open.")]
    async fn close_terminal(
        &self,
        Parameters(args): Parameters<CloseTerminalArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.app.close_terminal(&args.terminal);
        audit("close_terminal", None, &args.terminal, &result);
        Ok(tool_text(result))
    }

    #[tool(description = "Close a connection and its terminals.")]
    async fn close_connection(
        &self,
        Parameters(args): Parameters<HostArg>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.app.close_connection(&args.host);
        audit("close_connection", Some(&args.host), "", &result);
        Ok(tool_text(result))
    }

    #[tool(
        description = "Type one command into a live terminal and return what it prints. A dead terminal is reported; work is not moved to another terminal."
    )]
    async fn terminal_run(
        &self,
        Parameters(args): Parameters<TerminalRunArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self
            .app
            .terminal_run(
                &args.command,
                args.connection.as_deref(),
                args.terminal.as_deref(),
            )
            .await;
        audit(
            "terminal_run",
            args.connection.as_deref(),
            &args.command,
            &result,
        );
        Ok(tool_text(result))
    }
}

#[tool_handler(
    name = "gssh",
    version = "0.1.0",
    instructions = "Headless g-ssh for saved hosts. Tools: list_hosts, ssh_exec, start_forward, stop_forward, list_sessions, open_connection, open_terminal, switch_session, close_terminal, close_connection, terminal_run. Unknown or changed host keys fail closed. Keyboard-interactive prompts are denied."
)]
impl ServerHandler for Mcp {}

fn audit(tool: &str, host: Option<&str>, request: &str, result: &Result<String, String>) {
    let saved = gssh::mcp_audit::record(gssh::mcp_audit::CommandAudit {
        tool: tool.to_string(),
        host: host.map(str::to_string),
        request: request.to_string(),
        ok: result.is_ok(),
        error: result.as_ref().err().cloned(),
    });
    if let Err(error) = saved {
        tracing::warn!(tool, %error, "mcp audit row was not written");
    }
}

fn forward_request(args: &ForwardArgs) -> String {
    match args
        .bind_address
        .as_deref()
        .map(str::trim)
        .filter(|bind| !bind.is_empty())
    {
        Some(bind) => format!(
            "bind {bind}:{} -> {}:{}",
            args.local_port, args.remote_host, args.remote_port
        ),
        None => format!(
            "local {} -> {}:{}",
            args.local_port, args.remote_host, args.remote_port
        ),
    }
}

fn tool_text(result: Result<String, String>) -> CallToolResult {
    match result {
        Ok(body) => CallToolResult::success(vec![ContentBlock::text(body)]),
        Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
    }
}

fn main() -> anyhow::Result<()> {
    // Before the vault key exists in this process. On Windows the function
    // is a no-op; Unix builds match the GUI and disable core dumps.
    gssh::vault::memory::disable_core_dumps();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let app = unlock()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("tokio runtime")?;
    runtime.block_on(async {
        let running = Mcp { app: Arc::new(app) }
            .serve(stdio())
            .await
            .context("mcp stdio")?;
        running.waiting().await.context("mcp session")?;
        Ok(())
    })
}

fn unlock() -> anyhow::Result<App> {
    if let Some(dir) = std::env::var_os("GSSH_DATA_DIR") {
        let path = PathBuf::from(dir);
        if path.as_os_str().is_empty() {
            anyhow::bail!("GSSH_DATA_DIR is empty");
        }
        gssh::app::set_data_dir(path);
    }
    let password = take_password()?;
    let path = gssh::vault::default_vault_path().context("vault path")?;
    let vault = gssh::vault::VaultManager::unlock_with_password(&path, &password)
        .map_err(|e| anyhow::anyhow!("could not unlock {}: {e}", path.display()))?;
    drop(password);
    let hosts = vault
        .list_entries()
        .map(|entries| entries.len())
        .unwrap_or(0);
    tracing::info!(path = %path.display(), hosts, "vault unlocked");
    App::new(vault).map_err(anyhow::Error::msg)
}

fn take_password() -> anyhow::Result<SecretString> {
    let password =
        std::env::var(PASSWORD_ENV).map_err(|_| anyhow::anyhow!("{PASSWORD_ENV} is not set"))?;
    // Safety: startup, before the runtime or any other thread exists, so no
    // other thread is reading the environment. The client that spawned us
    // still has the value; this only stops later children from inheriting it.
    unsafe { std::env::remove_var(PASSWORD_ENV) };
    if password.is_empty() {
        anyhow::bail!("{PASSWORD_ENV} is empty");
    }
    Ok(SecretString::from(password))
}
