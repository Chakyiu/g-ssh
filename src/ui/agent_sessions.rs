//! Agent tools that list, open, switch, and close terminals and connections.
//!
//! The chat still lives on the host where it was opened. These tools let that
//! chat keep working after the user, or the agent, moves to another shell.

use gpui::{App, Context, Entity, Global, WeakEntity};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::ui::app::AppView;
use gssh::ssh::shell::ShellHandle;
use gssh::vault::ServerEntry;

pub(crate) const LIST_SESSIONS: &str = "list_sessions";
pub(crate) const OPEN_CONNECTION: &str = "open_connection";
pub(crate) const OPEN_TERMINAL: &str = "open_terminal";
pub(crate) const SWITCH_SESSION: &str = "switch_session";
pub(crate) const CLOSE_TERMINAL: &str = "close_terminal";
pub(crate) const CLOSE_CONNECTION: &str = "close_connection";
pub(crate) const LOCAL_CONNECTION: &str = "local";

pub(crate) const SESSION_PROMPT: &str = "\
You can work across open connections and terminals. Call list_sessions to see them. \
open_connection opens a saved host. open_terminal opens another shell on a connection. \
switch_session chooses where later run_command calls go. close_terminal and close_connection \
shut one down. A command runs in the selected terminal, or in the terminal named on that call. \
If a terminal or connection is stale or dead, the tool says so and lists what is still live. \
Do not assume a command ran on a different terminal than the one named in the result.";

struct GlobalAppView(WeakEntity<AppView>);

impl Global for GlobalAppView {}

pub(crate) fn install(app: Entity<AppView>, cx: &mut App) {
    cx.set_global(GlobalAppView(app.downgrade()));
}

pub(crate) fn app_view(cx: &App) -> Option<Entity<AppView>> {
    cx.try_global::<GlobalAppView>()?.0.upgrade()
}

pub(crate) fn is_session_tool(name: &str) -> bool {
    matches!(
        name,
        LIST_SESSIONS
            | OPEN_CONNECTION
            | OPEN_TERMINAL
            | SWITCH_SESSION
            | CLOSE_TERMINAL
            | CLOSE_CONNECTION
    )
}

pub(crate) fn session_tool_needs_approval(name: &str) -> bool {
    matches!(
        name,
        OPEN_CONNECTION | OPEN_TERMINAL | CLOSE_TERMINAL | CLOSE_CONNECTION
    )
}

pub(crate) fn tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": LIST_SESSIONS,
                "description": "List open connections and their terminals, including which one is selected and which are dead.",
                "parameters": { "type": "object", "properties": {} }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": OPEN_CONNECTION,
                "description": "Open a saved host as a connection with a terminal. The user must allow it.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "host": {
                            "type": "string",
                            "description": "Saved host id or unique label."
                        },
                        "reason": { "type": "string" }
                    },
                    "required": ["host"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": OPEN_TERMINAL,
                "description": "Open another terminal on a connection. The user must allow it.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "connection": {
                            "type": "string",
                            "description": "Connection id from list_sessions. Defaults to the selected connection."
                        },
                        "reason": { "type": "string" }
                    }
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": SWITCH_SESSION,
                "description": "Select the connection and terminal that later commands use.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "connection": { "type": "string" },
                        "terminal": { "type": "string" }
                    }
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": CLOSE_TERMINAL,
                "description": "Close one terminal. The last terminal on a connection stays; close the connection instead. The user must allow it.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "connection": { "type": "string" },
                        "terminal": { "type": "string" },
                        "reason": { "type": "string" }
                    },
                    "required": ["terminal"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": CLOSE_CONNECTION,
                "description": "Close a connection and its terminals. The user must allow it.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "connection": { "type": "string" },
                        "reason": { "type": "string" }
                    },
                    "required": ["connection"]
                }
            }
        }),
    ]
}

pub(crate) fn with_session_prompt(prompt: &str) -> String {
    if prompt.contains(LIST_SESSIONS) {
        prompt.to_string()
    } else {
        format!("{prompt}\n\n{SESSION_PROMPT}")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AgentTarget {
    pub connection: Option<String>,
    pub terminal: Option<String>,
}

pub(crate) fn arg_str(arguments: &str, key: &str) -> Option<String> {
    serde_json::from_str::<Value>(arguments)
        .ok()?
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(crate) fn session_tool_label(name: &str, arguments: &str) -> Result<String, String> {
    match name {
        LIST_SESSIONS => Ok("List open connections and terminals".into()),
        OPEN_CONNECTION => {
            let host = arg_str(arguments, "host")
                .ok_or_else(|| "open_connection needs a host.".to_string())?;
            Ok(format!("Open connection {host}"))
        }
        OPEN_TERMINAL => {
            let connection = arg_str(arguments, "connection")
                .unwrap_or_else(|| "the selected connection".into());
            Ok(format!("Open a terminal on {connection}"))
        }
        SWITCH_SESSION => {
            let connection = arg_str(arguments, "connection");
            let terminal = arg_str(arguments, "terminal");
            if connection.is_none() && terminal.is_none() {
                return Err("switch_session needs a connection or a terminal.".into());
            }
            Ok(format!(
                "Switch to {} {}",
                connection.unwrap_or_else(|| "the current connection".into()),
                terminal.unwrap_or_default()
            ))
        }
        CLOSE_TERMINAL => {
            let terminal = arg_str(arguments, "terminal")
                .ok_or_else(|| "close_terminal needs a terminal.".to_string())?;
            Ok(format!("Close terminal {terminal}"))
        }
        CLOSE_CONNECTION => {
            let connection = arg_str(arguments, "connection")
                .ok_or_else(|| "close_connection needs a connection.".to_string())?;
            Ok(format!("Close connection {connection}"))
        }
        other => Err(format!("This app does not run the tool {other}.")),
    }
}

pub(crate) fn stale_terminal_error(target: &str, listing: &str) -> String {
    format!(
        "The terminal {target} is stale or dead. The command was not typed, and in-flight work on that terminal was not moved. Live sessions:\n{listing}"
    )
}

impl AppView {
    pub(crate) fn agent_find_host(&self, host: &str, cx: &App) -> Result<ServerEntry, String> {
        let host = host.trim();
        if host.is_empty() {
            return Err("host is empty.".into());
        }
        let vault = self.vault_state.read(cx);
        let manager = vault
            .manager()
            .ok_or_else(|| "Unlock the vault to open a connection.".to_string())?;
        if let Ok(id) = Uuid::parse_str(host) {
            return manager.get_entry(id).map_err(|e| e.to_string());
        }
        let entries = manager.list_entries().map_err(|e| e.to_string())?;
        let labels: Vec<_> = entries.iter().filter(|entry| entry.label == host).collect();
        match labels.as_slice() {
            [one] => manager.get_entry(one.id).map_err(|e| e.to_string()),
            [] => {
                let names: Vec<_> = entries.iter().filter(|entry| entry.host == host).collect();
                match names.as_slice() {
                    [one] => manager.get_entry(one.id).map_err(|e| e.to_string()),
                    [] => Err(format!("no saved host matches '{host}'")),
                    _ => Err(format!("several hosts use '{host}'; pass the host id")),
                }
            }
            _ => Err(format!(
                "several hosts are labeled '{host}'; pass the host id"
            )),
        }
    }

    pub(crate) fn agent_list_sessions(&self, target: &AgentTarget, cx: &App) -> String {
        let mut connections = Vec::new();
        let local_shells = self.local_terminal.read(cx).agent_shells(cx);
        connections.push(json!({
            "id": LOCAL_CONNECTION,
            "label": "Local",
            "kind": "local",
            "status": if local_shells.iter().any(|shell| shell.2) { "live" } else { "dead" },
            "selected": target.connection.as_deref() == Some(LOCAL_CONNECTION),
            "terminals": local_shells.iter().enumerate().map(|(ix, (id, _, alive, active))| json!({
                "id": id,
                "title": crate::ui::terminal::tabs::local_tab_label(ix, None),
                "alive": alive,
                "active": active,
                "selected": target.terminal.as_deref() == Some(id.as_str()),
            })).collect::<Vec<_>>(),
        }));
        for session in &self.tabs {
            let session = session.read(cx);
            let status = if session.disconnected.is_some() || session.agent_connect_failed() {
                "dead"
            } else if session.terminals.is_empty() {
                "connecting"
            } else {
                "live"
            };
            let terminals: Vec<Value> = session
                .terminals
                .iter()
                .enumerate()
                .map(|(ix, terminal)| {
                    let view = terminal.read(cx);
                    json!({
                        "id": view.agent_id,
                        "title": crate::ui::terminal::tabs::tab_label(
                            session.conn_info.display_name(),
                            ix,
                            view.tab_title.as_deref(),
                        ),
                        "alive": session.disconnected.is_none(),
                        "selected": target.terminal.as_deref() == Some(view.agent_id.as_str()),
                    })
                })
                .collect();
            connections.push(json!({
                "id": session.server_id,
                "label": session.conn_info.display_name(),
                "kind": session.conn_info.kind.label(),
                "status": status,
                "selected": target.connection.as_deref() == Some(session.server_id.as_str()),
                "terminals": terminals,
            }));
        }
        serde_json::to_string_pretty(&json!({
            "selected": {
                "connection": target.connection,
                "terminal": target.terminal,
            },
            "connections": connections,
        }))
        .unwrap_or_else(|_| "{\"connections\":[]}".into())
    }

    pub(crate) fn agent_begin_open_connection(
        &mut self,
        host: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if host.eq_ignore_ascii_case(LOCAL_CONNECTION) {
            return Ok(LOCAL_CONNECTION.into());
        }
        let entry = self.agent_find_host(host, cx)?;
        if !entry.kind.uses_ssh() && entry.kind != gssh::vault::ConnectionKind::Telnet {
            return Err(format!("{} hosts have no terminal.", entry.kind.label()));
        }
        Ok(entry.id.to_string())
    }

    pub(crate) fn agent_open_connection_now(
        &mut self,
        id: Uuid,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.open_terminal_by_id(id, window, cx);
    }

    pub(crate) fn agent_connection_ready(&self, id: &str, cx: &App) -> Result<bool, String> {
        if id == LOCAL_CONNECTION {
            return Ok(self
                .local_terminal
                .read(cx)
                .agent_shells(cx)
                .iter()
                .any(|shell| shell.2));
        }
        let Some(ix) = self.tab_index_for_host(id, cx) else {
            return Ok(false);
        };
        let session = self.tabs[ix].read(cx);
        if session.agent_connect_failed() {
            return Err(format!(
                "Could not connect to {}.",
                session.conn_info.display_name()
            ));
        }
        if session.disconnected.is_some() {
            return Err(format!(
                "The connection to {} is dead.",
                session.conn_info.display_name()
            ));
        }
        Ok(!session.terminals.is_empty())
    }

    pub(crate) fn agent_begin_open_terminal(
        &mut self,
        connection: &str,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        if connection == LOCAL_CONNECTION {
            let before = self.local_terminal.read(cx).shell_count();
            if before >= 8 {
                return Err("Close a terminal tab to open another local shell.".into());
            }
            self.local_terminal
                .update(cx, |local, cx| local.open_shell(cx));
            return Ok(before);
        }
        let Some(ix) = self.tab_index_for_host(connection, cx) else {
            return Err(stale_terminal_error(
                connection,
                &self.agent_list_sessions(&AgentTarget::default(), cx),
            ));
        };
        let session = self.tabs[ix].clone();
        let before = session.read(cx).terminals.len();
        if session.read(cx).disconnected.is_some() {
            return Err(format!(
                "The connection to {} is dead. Open it again before adding a terminal.",
                session.read(cx).conn_info.display_name()
            ));
        }
        session.update(cx, |session, cx| session.open_extra_terminal(cx));
        Ok(before)
    }

    pub(crate) fn agent_terminal_opened(
        &self,
        connection: &str,
        before: usize,
        cx: &App,
    ) -> Option<String> {
        if connection == LOCAL_CONNECTION {
            let shells = self.local_terminal.read(cx).agent_shells(cx);
            return (shells.len() > before).then(|| shells.last().unwrap().0.clone());
        }
        let ix = self.tab_index_for_host(connection, cx)?;
        let session = self.tabs[ix].read(cx);
        (session.terminals.len() > before)
            .then(|| session.terminals.last().unwrap().read(cx).agent_id.clone())
    }

    pub(crate) fn agent_switch(
        &mut self,
        connection: Option<&str>,
        terminal: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<AgentTarget, String> {
        let listing = self.agent_list_sessions(&AgentTarget::default(), cx);
        if let Some(terminal) = terminal {
            if let Some(found) = self.find_terminal(terminal, cx) {
                self.activate_found(&found, cx);
                return Ok(AgentTarget {
                    connection: Some(found.connection),
                    terminal: Some(found.terminal),
                });
            }
            return Err(stale_terminal_error(terminal, &listing));
        }
        let Some(connection) = connection else {
            return Err("switch_session needs a connection or a terminal.".into());
        };
        if connection == LOCAL_CONNECTION {
            let shells = self.local_terminal.read(cx).agent_shells(cx);
            let Some(live) = shells.iter().find(|shell| shell.2).or(shells.first()) else {
                return Err(stale_terminal_error(connection, &listing));
            };
            return Ok(AgentTarget {
                connection: Some(LOCAL_CONNECTION.into()),
                terminal: Some(live.0.clone()),
            });
        }
        let Some(ix) = self.tab_index_for_host(connection, cx) else {
            return Err(stale_terminal_error(connection, &listing));
        };
        let session = &self.tabs[ix];
        if session.read(cx).disconnected.is_some() || session.read(cx).terminals.is_empty() {
            return Err(stale_terminal_error(connection, &listing));
        }
        let terminal = session
            .read(cx)
            .active_terminal()
            .or_else(|| session.read(cx).terminals.first())
            .map(|terminal| terminal.read(cx).agent_id.clone());
        self.change_active_tab(ix, cx);
        Ok(AgentTarget {
            connection: Some(connection.to_string()),
            terminal,
        })
    }

    pub(crate) fn agent_close_terminal(
        &mut self,
        connection: Option<&str>,
        terminal: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let listing = self.agent_list_sessions(&AgentTarget::default(), cx);
        let Some(found) = self.find_terminal(terminal, cx) else {
            return Err(stale_terminal_error(terminal, &listing));
        };
        if let Some(connection) = connection {
            if found.connection != connection {
                return Err(format!(
                    "Terminal {terminal} is not on connection {connection}."
                ));
            }
        }
        if found.connection == LOCAL_CONNECTION {
            if self.local_terminal.read(cx).shell_count() < 2 {
                return Err("The last local terminal stays open.".into());
            }
            self.local_terminal
                .update(cx, |local, cx| local.close_shell_at(found.index, cx));
            return Ok(format!("Closed terminal {terminal}."));
        }
        let Some(ix) = self.tab_index_for_host(&found.connection, cx) else {
            return Err(stale_terminal_error(terminal, &listing));
        };
        if self.tabs[ix].read(cx).terminals.len() < 2 {
            return Err(
                "The last terminal on a connection stays open. Close the connection instead."
                    .into(),
            );
        }
        self.tabs[ix].update(cx, |session, cx| session.close_terminal(found.index, cx));
        Ok(format!("Closed terminal {terminal}."))
    }

    pub(crate) fn agent_close_connection(
        &mut self,
        connection: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if connection == LOCAL_CONNECTION {
            return Err("The local terminal connection stays open.".into());
        }
        let listing = self.agent_list_sessions(&AgentTarget::default(), cx);
        let Some(ix) = self.tab_index_for_host(connection, cx) else {
            return Err(stale_terminal_error(connection, &listing));
        };
        self.close_tab(ix, cx);
        Ok(format!("Closed connection {connection}."))
    }

    pub(crate) fn agent_shell(
        &self,
        target: &AgentTarget,
        fallback: Option<ShellHandle>,
        cx: &App,
    ) -> Result<ShellHandle, String> {
        let listing = || self.agent_list_sessions(target, cx);
        if let Some(terminal) = target.terminal.as_deref() {
            if let Some(found) = self.find_terminal(terminal, cx) {
                if !found.alive {
                    return Err(stale_terminal_error(terminal, &listing()));
                }
                return Ok(found.shell);
            }
            return Err(stale_terminal_error(terminal, &listing()));
        }
        if let Some(connection) = target.connection.as_deref() {
            if connection == LOCAL_CONNECTION {
                let shells = self.local_terminal.read(cx).agent_shells(cx);
                if let Some(live) = shells.iter().find(|shell| shell.3 && shell.2) {
                    return Ok(live.1.clone());
                }
                return Err(stale_terminal_error(connection, &listing()));
            }
            let Some(ix) = self.tab_index_for_host(connection, cx) else {
                return Err(stale_terminal_error(connection, &listing()));
            };
            let session = self.tabs[ix].read(cx);
            if session.disconnected.is_some() {
                return Err(stale_terminal_error(connection, &listing()));
            }
            return session
                .shell_handle(cx)
                .ok_or_else(|| stale_terminal_error(connection, &listing()));
        }
        fallback.ok_or_else(|| "The terminal is not open. The command was not typed.".into())
    }

    fn find_terminal(&self, terminal: &str, cx: &App) -> Option<FoundTerminal> {
        for (index, shell) in self
            .local_terminal
            .read(cx)
            .agent_shells(cx)
            .into_iter()
            .enumerate()
        {
            if shell.0 == terminal {
                return Some(FoundTerminal {
                    connection: LOCAL_CONNECTION.into(),
                    terminal: shell.0,
                    index,
                    alive: shell.2,
                    shell: shell.1,
                });
            }
        }
        for session in &self.tabs {
            let session_ref = session.read(cx);
            for (index, view) in session_ref.terminals.iter().enumerate() {
                let view = view.read(cx);
                if view.agent_id == terminal {
                    return Some(FoundTerminal {
                        connection: session_ref.server_id.clone(),
                        terminal: view.agent_id.clone(),
                        index,
                        alive: session_ref.disconnected.is_none(),
                        shell: view.shell.clone(),
                    });
                }
            }
        }
        None
    }

    fn activate_found(&mut self, found: &FoundTerminal, cx: &mut Context<Self>) {
        if found.connection == LOCAL_CONNECTION {
            self.local_terminal
                .update(cx, |local, cx| local.activate_shell(found.index, cx));
            return;
        }
        if let Some(ix) = self.tab_index_for_host(&found.connection, cx) {
            self.tabs[ix].update(cx, |session, cx| session.activate_terminal(found.index, cx));
            self.change_active_tab(ix, cx);
        }
    }
}

struct FoundTerminal {
    connection: String,
    terminal: String,
    index: usize,
    alive: bool,
    shell: ShellHandle,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tools_need_the_ids_they_act_on() {
        assert!(session_tool_label(OPEN_CONNECTION, "{}").is_err());
        assert_eq!(
            session_tool_label(OPEN_CONNECTION, r#"{"host":"case-ai"}"#).unwrap(),
            "Open connection case-ai"
        );
        assert!(session_tool_label(CLOSE_TERMINAL, "{}").is_err());
        assert!(session_tool_label(SWITCH_SESSION, "{}").is_err());
        assert!(session_tool_label(LIST_SESSIONS, "{}").is_ok());
    }

    #[test]
    fn a_dead_terminal_error_keeps_the_live_list() {
        let error = stale_terminal_error("term-1", "{\"connections\":[]}");
        assert!(error.contains("stale or dead"));
        assert!(error.contains("was not moved"));
        assert!(error.contains("connections"));
    }

    #[test]
    fn a_custom_prompt_still_learns_the_session_tools() {
        let prompt = with_session_prompt("Be brief.");
        assert!(prompt.contains("Be brief."));
        assert!(prompt.contains(LIST_SESSIONS));
        assert_eq!(with_session_prompt(&prompt), prompt);
    }
}
