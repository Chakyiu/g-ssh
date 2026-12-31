use std::path::PathBuf;

use crate::ui::scale::px;
use gpui::prelude::*;
use gpui::{
    actions, div, AnyElement, AnyWindowHandle, App, Context, DragMoveEvent, Entity, EntityId,
    FocusHandle, Focusable, ModifiersChangedEvent, StyleRefinement, SystemNotification, Task,
    WeakEntity, Window,
};

use gpui_component::{
    button::{Button, ButtonVariants as _},
    dialog::{DialogAction, DialogFooter, DialogHeader, DialogTitle},
    h_flex,
    tooltip::Tooltip,
    v_flex, ActiveTheme as _, Icon, IconName, WindowExt as _,
};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::files::associations::{FileAssociations, SharedFileAssociations};
use crate::open_tabs::OpenTabs;
use crate::preferences::Preferences;
use crate::ui::chrome;
use crate::ui::hints;
use crate::ui::hosts::bundle::{export_file_name, BundlePasswordEvent, BundlePasswordView};
use crate::ui::hosts::form::{FormEvent, FormMode, ServerFormView};
use crate::ui::hosts::import::{plural, ImportView, ImportViewEvent};
use crate::ui::hosts::list::{ServersView, ServersViewEvent};
use crate::ui::hosts::sidebar::{
    sidebar_resize_handle, HostStatus, Sidebar, SidebarEvent, SidebarResize,
};
use crate::ui::keyboard::bind_chord;
use crate::ui::local::LocalTerminal;
use crate::ui::palette::{CommandPalette, CommandPaletteEvent, PaletteCommand};
use crate::ui::session::{connect_time_message, ForwardRuntime, ServerSession, ServerSessionEvent};
use crate::ui::settings::{SettingsSection, SettingsView, SettingsViewEvent};
use crate::ui::sftp::browser::TransferKind;
use crate::ui::sftp::conflict::transfer_conflict_dialog;
use crate::ui::sftp::picker::{AppPicker, AppPickerEvent};
use crate::ui::sync::SyncService;
use crate::ui::terminal::script::{script_steps, ScriptStep};
use crate::ui::updates::consent::{UpdateConsentEvent, UpdateConsentView};
use crate::ui::updates::dialog::{UpdateView, UpdateViewEvent};
use crate::ui::updates::service::{Download, UpdateService};
use crate::ui::vault::passphrase::{PassphrasePromptEvent, PassphrasePromptView};
use crate::ui::workspace::{FrontTab, WorkKind, Workspace, WorkspaceEvent};
use crate::ui::{dialog_chrome, dialog_form, dialog_narrow, dialog_wide, VaultState};
use gssh::ssh::connection::{Connection, ResolvedProxy};
use gssh::ssh::route::{self, CredentialIssue};
use gssh::ssh::target::{find_saved_host, find_saved_jump_host, SshTarget};
use gssh::ssh::{AuthCredential, ForwardState, SshHop, SshRoute, TransferOutcome};
use gssh::telnet::TelnetTarget;
use gssh::vault::{AuthMethod, ConnectionKind, ExportScope, ServerEntry};

actions!(
    app_view,
    [
        ToggleSettings,
        ToggleCommandPalette,
        LockVault,
        NewConnection,
        ToggleFilesFocus,
        NewTerminal,
        ToggleSftpPane,
        ToggleSidebar,
        ToggleServerPanel,
        CloseTab,
        NextTab,
        PrevTab,
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        ActivateTab4,
        ActivateTab5,
        ActivateTab6,
        ActivateTab7,
        ActivateTab8,
        ActivateTab9,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        Quit,
    ]
);

/// Move the interface zoom by `steps` and repaint. One step is 10%.
pub(crate) fn step_interface_scale(steps: i32, cx: &mut App) {
    let next = crate::ui::scale::step(Preferences::ui_scale(cx), steps);
    set_interface_scale(next, cx);
}

/// Put the interface back to the designed size and repaint.
pub(crate) fn reset_interface_scale(cx: &mut App) {
    set_interface_scale(crate::ui::scale::DEFAULT_UI_SCALE, cx);
}

fn set_interface_scale(scale: f32, cx: &mut App) {
    if !Preferences::set_ui_scale(scale, cx) {
        return;
    }
    crate::theme::sync_ui_scale(cx);
    cx.refresh_windows();
}

pub fn init(cx: &mut App) {
    crate::ui::palette::init(cx);

    // A global handler, so it also works on the lock screens.
    cx.on_action(|_: &Quit, cx| {
        tracing::info!("quit from the keyboard");
        cx.quit();
    });
    // Zoom the whole interface, not only the terminal font. `+` is Shift+=
    // on a US layout, and the unshifted equals key zooms in too.
    cx.on_action(|_: &ZoomIn, cx| step_interface_scale(1, cx));
    cx.on_action(|_: &ZoomOut, cx| step_interface_scale(-1, cx));
    cx.on_action(|_: &ResetZoom, cx| reset_interface_scale(cx));

    // `bind_chord` also registers each chord as it arrives on the Russian
    // layout; chords with no letter in them come out as a single binding.
    #[cfg(target_os = "macos")]
    {
        bind_chord(cx, "cmd-q", Quit, None);
        bind_chord(cx, "cmd-=", ZoomIn, None);
        bind_chord(cx, "cmd-shift-=", ZoomIn, None);
        bind_chord(cx, "cmd--", ZoomOut, None);
        bind_chord(cx, "cmd-0", ResetZoom, None);
        bind_chord(cx, "cmd-,", ToggleSettings, None);
        bind_chord(cx, "cmd-p", ToggleCommandPalette, None);
        bind_chord(cx, "cmd-l", LockVault, None);
        bind_chord(cx, "cmd-t", NewConnection, None);
        bind_chord(cx, "cmd-shift-t", NewTerminal, None);
        bind_chord(cx, "cmd-b", ToggleSftpPane, None);
        bind_chord(cx, "ctrl-cmd-s", ToggleSidebar, None);
        bind_chord(cx, "cmd-i", ToggleServerPanel, None);
        bind_chord(cx, "cmd-w", CloseTab, None);
        bind_chord(cx, "cmd-shift-e", ToggleFilesFocus, None);
        bind_chord(cx, "cmd-shift-]", NextTab, None);
        bind_chord(cx, "cmd-shift-[", PrevTab, None);
        bind_chord(cx, "cmd-1", ActivateTab1, None);
        bind_chord(cx, "cmd-2", ActivateTab2, None);
        bind_chord(cx, "cmd-3", ActivateTab3, None);
        bind_chord(cx, "cmd-4", ActivateTab4, None);
        bind_chord(cx, "cmd-5", ActivateTab5, None);
        bind_chord(cx, "cmd-6", ActivateTab6, None);
        bind_chord(cx, "cmd-7", ActivateTab7, None);
        bind_chord(cx, "cmd-8", ActivateTab8, None);
        bind_chord(cx, "cmd-9", ActivateTab9, None);
    }

    // Windows/Linux equivalents. Plain Ctrl+P/T/W/L belong to readline at a shell
    // prompt, so the chords that would collide take Ctrl+Shift, the same
    // convention Windows Terminal uses. Tab cycling goes through Ctrl+Tab:
    // bracket keys are shifted on most layouts, so "ctrl-shift-]" would arrive
    // as "ctrl-}" and never match.
    #[cfg(not(target_os = "macos"))]
    {
        bind_chord(cx, "ctrl-=", ZoomIn, None);
        bind_chord(cx, "ctrl-shift-=", ZoomIn, None);
        bind_chord(cx, "ctrl--", ZoomOut, None);
        bind_chord(cx, "ctrl-0", ResetZoom, None);
        bind_chord(cx, "ctrl-,", ToggleSettings, None);
        bind_chord(cx, "ctrl-shift-p", ToggleCommandPalette, None);
        bind_chord(cx, "ctrl-shift-l", LockVault, None);
        bind_chord(cx, "ctrl-shift-t", NewConnection, None);
        bind_chord(cx, "ctrl-shift-n", NewTerminal, None);
        bind_chord(cx, "ctrl-shift-b", ToggleSftpPane, None);
        bind_chord(cx, "ctrl-shift-s", ToggleSidebar, None);
        bind_chord(cx, "ctrl-shift-i", ToggleServerPanel, None);
        bind_chord(cx, "ctrl-shift-w", CloseTab, None);
        bind_chord(cx, "ctrl-shift-e", ToggleFilesFocus, None);
        bind_chord(cx, "ctrl-tab", NextTab, None);
        bind_chord(cx, "ctrl-shift-tab", PrevTab, None);
        bind_chord(cx, "ctrl-1", ActivateTab1, None);
        bind_chord(cx, "ctrl-2", ActivateTab2, None);
        bind_chord(cx, "ctrl-3", ActivateTab3, None);
        bind_chord(cx, "ctrl-4", ActivateTab4, None);
        bind_chord(cx, "ctrl-5", ActivateTab5, None);
        bind_chord(cx, "ctrl-6", ActivateTab6, None);
        bind_chord(cx, "ctrl-7", ActivateTab7, None);
        bind_chord(cx, "ctrl-8", ActivateTab8, None);
        bind_chord(cx, "ctrl-9", ActivateTab9, None);
    }
}

/// Label on the title-bar palette trigger. Must track the binding above.
#[cfg(target_os = "macos")]
const PALETTE_SHORTCUT: &str = "\u{2318}P";
#[cfg(not(target_os = "macos"))]
const PALETTE_SHORTCUT: &str = "Ctrl+Shift+P";

/// How long after an unlock the "Check for updates?" question waits.
const UPDATE_QUESTION_DELAY: std::time::Duration = std::time::Duration::from_millis(600);
/// How long small vault changes, like the last folder of a host, wait before
/// they are written. Folder changes come in bursts.
const VAULT_SAVE_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

/// Shown next to "Lock now" and the palette command. Must track the binding above.
#[cfg(target_os = "macos")]
pub const LOCK_SHORTCUT: &str = "\u{2318}L";
#[cfg(not(target_os = "macos"))]
pub const LOCK_SHORTCUT: &str = "Ctrl+Shift+L";

/// Shown on the sidebar button and in the palette. Must track the binding above.
#[cfg(target_os = "macos")]
pub const SIDEBAR_SHORTCUT: &str = "\u{2303}\u{2318}S";
#[cfg(not(target_os = "macos"))]
pub const SIDEBAR_SHORTCUT: &str = "Ctrl+Shift+S";

/// What a connect that may first ask for a key passphrase is for.
#[derive(Clone)]
enum ConnectIntent {
    /// Open the host's terminal as a tab.
    OpenTab,
    /// Open the host's files as an SFTP tab.
    OpenSftp,
    /// Show the host's files in the left pane of this session.
    AttachLeft(WeakEntity<ServerSession>),
    /// Connect again in this session's existing tab, so the tab stays put.
    Replace(WeakEntity<ServerSession>),
}

pub struct AppView {
    focus_handle: FocusHandle,
    /// The tab the keys were last given to. When another tab comes to the
    /// front, `focus_front_tab_if_changed` moves them there.
    focused_tab: Option<EntityId>,
    /// Waits out `hints::SHOW_DELAY` while the modifier is held.
    hint_task: Option<Task<()>>,
    /// Writes the vault once small changes stop coming, see `save_vault_soon`.
    vault_save_task: Option<Task<()>>,
    pub(crate) vault_state: Entity<VaultState>,
    servers_view: Entity<ServersView>,
    sidebar: Entity<Sidebar>,
    /// Host and key the open form already warned about; see
    /// `asks_before_sharing_key`.
    key_share_asked: Option<(Uuid, Uuid)>,
    settings_view: Option<Entity<SettingsView>>,
    command_palette: Option<Entity<CommandPalette>>,
    /// Server id and snippet id. When the matching session emits `Connected`,
    /// the snippet runs on it.
    pending_snippet_for_server: Option<(String, Uuid)>,
    /// Sessions that connected while the vault was locked. Their startup
    /// snippet lives in the vault, so it runs once the vault is open again.
    sessions_owed_startup_snippet: Vec<WeakEntity<ServerSession>>,
    /// Dead sessions that asked for a fresh connection while the vault was
    /// locked (a wake from sleep does this).
    sessions_owed_reconnect: Vec<WeakEntity<ServerSession>>,
    /// An "open with" request that arrived while the vault was locked.
    picker_owed_after_unlock: Option<(String, PathBuf)>,
    /// The tabs of the last run. They need the vault, so they open on the
    /// first unlock; until then the file must not be written over.
    tabs_owed_after_unlock: Option<OpenTabs>,
    status: String,
    status_clear_task: Option<Task<()>>,
    pub(crate) window_handle: AnyWindowHandle,
    file_associations: SharedFileAssociations,
    pub(crate) tabs: Vec<Entity<ServerSession>>,
    active_tab: usize,
    /// Terminal and SFTP tabs, including splits across connections.
    workspace: Entity<Workspace>,
    /// A shell on this computer. It stays up when the user switches away.
    pub(crate) local_terminal: Entity<LocalTerminal>,
    /// The local tab is the one in front of the workspace strip.
    showing_local: bool,
}

fn saved_host_name(vm: &gssh::vault::VaultManager, id: Uuid) -> Option<String> {
    let entry = vm.get_entry(id).ok()?;
    Some(if entry.label.is_empty() {
        entry.host
    } else {
        entry.label
    })
}

fn export_heading(vm: &gssh::vault::VaultManager, scope: ExportScope) -> String {
    match scope {
        ExportScope::Connection(id) => {
            saved_host_name(vm, id).unwrap_or_else(|| "Connection".into())
        }
        ExportScope::Group(id) => vm
            .list_group_paths()
            .into_iter()
            .find(|(group_id, _)| *group_id == id)
            .map(|(_, path)| path)
            .unwrap_or_else(|| "Folder".into()),
    }
}

impl Focusable for AppView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AppView {
    pub fn new(
        vault_state: Entity<VaultState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let servers_view = cx.new(|cx| ServersView::new(vault_state.clone(), window, cx));
        let sidebar = cx.new(|cx| Sidebar::new(vault_state.clone(), window, cx));
        let workspace = cx.new(|_| Workspace::default());
        let local_terminal = cx.new(|cx| LocalTerminal::new(vault_state.clone(), cx));
        // Both the sidebar and the full host list open the same menu here.
        // A local shell can start or stop without changing the remote tabs.
        cx.observe(&sidebar, |_, _, cx| cx.notify()).detach();
        cx.observe(&local_terminal, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &local_terminal,
            window,
            |this, _, event, window, cx| match event {
                crate::ui::local::LocalTerminalEvent::OpenAgentSettings => {
                    this.open_settings_at(SettingsSection::Agent, window, cx);
                }
                crate::ui::local::LocalTerminalEvent::Status(message) => {
                    this.set_status(message.clone(), cx);
                }
            },
        )
        .detach();

        cx.observe(&vault_state, |this, _, cx| {
            this.follow_renamed_hosts(cx);
            // The chat button reads the agent switch, so it has to redraw with it.
            cx.notify();
        })
        .detach();
        // The title bar shows the update mark.
        cx.observe(&UpdateService::global(cx), |_, _, cx| cx.notify())
            .detach();

        cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
            SidebarEvent::OpenServer(id) => this.open_server_by_id(*id, window, cx),
            SidebarEvent::OpenSftp(id) => this.open_sftp_by_id(*id, window, cx),
            SidebarEvent::OpenTerminal(id) => this.open_terminal_by_id(*id, window, cx),
            SidebarEvent::CloseSessionRequested(id) => this.confirm_close_session(*id, window, cx),
            SidebarEvent::CloseAllSessionsRequested => this.confirm_close_all_sessions(window, cx),
            SidebarEvent::AddServerRequested => this.show_server_form(FormMode::Add, window, cx),
            SidebarEvent::ShowAllServers => this.show_all_servers(cx),
            SidebarEvent::OpenLocal => this.show_local(window, cx),
            SidebarEvent::EditServerRequested(id) => this.show_edit_form(*id, window, cx),
            SidebarEvent::DuplicateServerRequested(id) => this.duplicate_server(*id, cx),
            SidebarEvent::DeleteServerRequested(id) => this.show_remove_dialog(*id, window, cx),
            SidebarEvent::ExportRequested(scope) => this.begin_export(*scope, window, cx),
            SidebarEvent::SettingsRequested => this.toggle_settings(window, cx),
        })
        .detach();

        cx.subscribe_in(
            &workspace,
            window,
            |this, _, event, window, cx| match event {
                WorkspaceEvent::Activated(front) => match front {
                    FrontTab::Host(id) => {
                        if let Some(idx) = this.tab_index_for_host(id, cx) {
                            // A connection coming forward leaves the local tab,
                            // including when that connection was already active.
                            let show_it = this.showing_local || this.active_tab != idx;
                            this.showing_local = false;
                            if show_it {
                                this.change_active_tab(idx, cx);
                                this.focus_front_tab(window, cx);
                            }
                        }
                    }
                    FrontTab::Local => {
                        this.showing_local = true;
                        this.sidebar
                            .update(cx, |sidebar, cx| sidebar.show_local(cx));
                        this.focus_local_terminal(window, cx);
                        cx.notify();
                    }
                },
                WorkspaceEvent::LocalDismissed => {
                    this.showing_local = false;
                    this.show_all_servers(cx);
                }
                WorkspaceEvent::SessionUnused(session) => {
                    if let Some(idx) = this.tabs.iter().position(|tab| tab == session) {
                        this.close_tab(idx, cx);
                    }
                }
                WorkspaceEvent::OrderChanged(order) => this.apply_tab_order(order, cx),
            },
        )
        .detach();

        cx.subscribe_in(
            &servers_view,
            window,
            |this, _, event, window, cx| match event {
                ServersViewEvent::OpenServer(summary) => {
                    this.open_server_by_id(summary.id, window, cx)
                }
                ServersViewEvent::ShowHostMenu(id, position) => {
                    this.sidebar
                        .update(cx, |sidebar, cx| sidebar.show_host_menu(*id, *position, cx));
                }
                ServersViewEvent::AddServerRequested => {
                    this.show_server_form(FormMode::Add, window, cx)
                }
                ServersViewEvent::ImportRequested => this.show_import_dialog(window, cx),
                ServersViewEvent::ImportFileRequested => this.begin_import_file(window, cx),
                ServersViewEvent::ExportRequested(scope) => this.begin_export(*scope, window, cx),
                ServersViewEvent::EditServerRequested(id) => this.show_edit_form(*id, window, cx),
                ServersViewEvent::DuplicateServerRequested(id) => this.duplicate_server(*id, cx),
                ServersViewEvent::DeleteServerRequested(id) => {
                    this.show_remove_dialog(*id, window, cx)
                }
            },
        )
        .detach();

        cx.observe_window_activation(window, |this, window, cx| {
            // The modifier may be let go in another app, out of our sight.
            if !window.is_window_active() {
                this.hint_task = None;
                hints::set_shown(false, window, cx);
            }
            // Behind a lock screen this view is not on screen; taking focus
            // here would leave the password field without it.
            if this.is_vault_locked(cx) {
                return;
            }
            if !window.is_window_active() {
                return;
            }
            // A host shared while the user was away shows up when they come back.
            SyncService::global(cx).update(cx, |service, cx| service.refresh_if_stale(cx));
            // A field, a file pane or a dialog that has the keys keeps them.
            // Otherwise they go to the terminal, so that coming back to g-ssh
            // and pasting works without a click first.
            let is_unclaimed = window.focused(cx).is_none() || this.focus_handle.is_focused(window);
            if !is_unclaimed {
                return;
            }
            if this.is_overlay_open(window, cx) || !this.focus_active_terminal(window, cx) {
                this.focus_handle.focus(window, cx);
            }
        })
        .detach();

        // Sleep takes the network down with the machine, so every open session
        // comes back to a dead link and a backoff timer that was counting down
        // against a network that no longer existed.
        let weak_self = cx.entity().downgrade();
        cx.on_system_wake(move |cx| {
            weak_self
                .update(cx, |this, cx| this.retry_sessions_after_wake(cx))
                .ok();
        })
        .detach();

        cx.on_app_quit(|this, cx| {
            this.save_vault_now(cx);
            async {}
        })
        .detach();

        // Closing the window quits. Flush a vault write that is still waiting
        // out its delay before this view is dropped.
        let weak_for_close = cx.entity().downgrade();
        cx.on_window_closed(move |cx, _| {
            weak_for_close
                .update(cx, |this, cx| this.save_vault_now(cx))
                .ok();
        })
        .detach();

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        Self {
            focus_handle,
            focused_tab: None,
            hint_task: None,
            vault_save_task: None,
            vault_state,
            servers_view,
            sidebar,
            key_share_asked: None,
            settings_view: None,
            command_palette: None,
            pending_snippet_for_server: None,
            sessions_owed_startup_snippet: Vec::new(),
            sessions_owed_reconnect: Vec::new(),
            picker_owed_after_unlock: None,
            tabs_owed_after_unlock: Some(OpenTabs::load()),
            status: String::new(),
            status_clear_task: None,
            window_handle: window.window_handle(),
            file_associations: std::rc::Rc::new(std::cell::RefCell::new(
                FileAssociations::load_or_default(),
            )),
            tabs: vec![],
            active_tab: 0,
            workspace,
            local_terminal,
            showing_local: false,
        }
    }

    fn is_vault_locked(&self, cx: &App) -> bool {
        self.vault_state.read(cx).manager().is_none()
    }

    /// Lock the vault and leave every open session running behind the lock
    /// screen. Sessions keep the route they connected with, so they stay up
    /// and can reconnect without the vault.
    fn lock_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_vault_locked(cx) {
            return;
        }

        self.close_overlays(window, cx);

        self.vault_state.update(cx, |vault_state, cx| {
            vault_state.lock();
            cx.notify();
        });
        tracing::info!(open_sessions = self.tabs.len(), "vault locked");
        cx.notify();
    }

    /// Close what sits on top of the main view. Anything left open would keep
    /// vault data alive (an edit form holds cleartext credentials) and would
    /// be back on screen after the next unlock.
    fn close_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_view = None;
        self.command_palette = None;
        window.close_all_dialogs(cx);
        self.status.clear();
        self.status_clear_task = None;
    }

    /// Called by `RootView` when the vault was deleted. Unlike a lock, this
    /// closes the sessions too: each belongs to a host of the old vault, and
    /// the next vault to open here must not find them.
    pub fn close_everything(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlays(window, cx);
        let closed_sessions = self.tabs.len();
        self.picker_owed_after_unlock = None;
        self.tabs_owed_after_unlock = None;
        self.close_all_sessions(cx);
        tracing::info!(
            closed_sessions,
            "closed everything that belonged to the deleted vault"
        );
    }

    fn has_open_sessions(&self, cx: &App) -> bool {
        !self.tabs.is_empty() || self.local_terminal.read(cx).shell_count() > 0
    }

    fn close_all_sessions(&mut self, cx: &mut Context<Self>) {
        // One entry per connection, regardless of how many shells and file
        // tabs share it. Clear the surfaces together before saving the empty
        // tab list so no intermediate tab gets activated.
        for session in std::mem::take(&mut self.tabs) {
            session.update(cx, |session, cx| session.cleanup_before_close(cx));
        }
        self.local_terminal
            .update(cx, |local, cx| local.close_all(cx));
        self.workspace.update(cx, |workspace, cx| {
            workspace.clear();
            cx.notify();
        });
        self.pending_snippet_for_server = None;
        self.sessions_owed_startup_snippet.clear();
        self.sessions_owed_reconnect.clear();
        self.showing_local = false;
        self.change_active_tab(0, cx);
    }

    fn confirm_close_session(&self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(idx) = self.tab_index_for_host(&id.to_string(), cx) else {
            return;
        };
        let Some(name) = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| saved_host_name(vm, id))
        else {
            return;
        };
        let session = self.tabs[idx].entity_id();
        let generation = self.tabs[idx].read(cx).connection_generation;
        self.show_close_dialog(
            format!("Close session for {name}?"),
            "This will close all terminals, SFTP tabs and remote desktop connections for this host only. Running commands and file transfers may be interrupted.",
            "Close session",
            move |this, cx| {
                let open = this.tabs.iter().map(|tab| {
                    (tab.entity_id(), tab.read(cx).connection_generation)
                });
                if let Some(idx) = confirmed_session_index(session, generation, open) {
                    this.close_tab(idx, cx);
                }
            },
            window,
            cx,
        );
    }

    fn confirm_close_all_sessions(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_open_sessions(cx) {
            return;
        }
        self.show_close_dialog(
            "Close all sessions?",
            "This will close every session in g-ssh, including local terminals and sessions on other hosts. Running commands and file transfers may be interrupted.",
            "Close all",
            Self::close_all_sessions,
            window,
            cx,
        );
    }

    fn show_close_dialog(
        &self,
        title: impl Into<gpui::SharedString>,
        body: &'static str,
        confirm_label: &'static str,
        on_confirm: impl Fn(&mut Self, &mut Context<Self>) + Copy + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        let title = title.into();
        let cancel_button = cx.focus_handle();
        let close_button = cx.focus_handle();
        let initial_focus = std::cell::Cell::new(true);
        let app = cx.weak_entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                cancel_button.focus(window, cx);
            }
            // The dialog consumes Enter before the focused button sees it.
            // Only an explicit move to the destructive button should confirm.
            let dialog = dialog.on_ok({
                let close_button = close_button.clone();
                let app = app.clone();
                move |_, window, cx| {
                    if close_button.is_focused(window) {
                        app.update(cx, on_confirm).ok();
                    }
                    true
                }
            });
            let app = app.clone();
            let actions = DialogFooter::new()
                .child(
                    Button::new("cancel-close")
                        .track_focus(&cancel_button)
                        .ghost()
                        .child("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("confirm-close")
                        .track_focus(&close_button)
                        .danger()
                        .child(confirm_label)
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            app.update(cx, on_confirm).ok();
                        }),
                );
            dialog_chrome(dialog).w(dialog_narrow()).child(
                v_flex()
                    .p(px(12.))
                    .gap(px(8.))
                    .child(DialogHeader::new().child(DialogTitle::new().child(title.clone())))
                    .child(div().text_size(px(12.5)).child(body))
                    .child(actions),
            )
        });
    }

    /// Called by `RootView` each time the vault opens: put focus back where
    /// the user works and catch up on what could not be done while locked.
    pub fn resume_after_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);

        if let Some(open_tabs) = self.tabs_owed_after_unlock.take() {
            self.reopen_tabs(open_tabs, window, cx);
        }

        // Reconnects first. Each one stays in its own tab.
        for session in std::mem::take(&mut self.sessions_owed_reconnect) {
            if let Some(session) = session.upgrade() {
                self.reconnect_session(&session, window, cx);
            }
        }

        // The active tab then takes focus for its terminal, if it has one, and
        // brings back a conflict dialog that the lock closed. A reconnect may
        // have opened a passphrase prompt; focus must stay in it.
        if !window.has_active_dialog(cx) {
            self.set_active_tab(self.active_tab, window, cx);
        }

        for session in std::mem::take(&mut self.sessions_owed_startup_snippet) {
            if let Some(session) = session.upgrade() {
                self.run_startup_snippet(&session, cx);
            }
        }
        self.try_drain_pending_snippet(cx);
        if let Some((extension, local)) = self.picker_owed_after_unlock.take() {
            self.show_picker_for(extension, local, cx);
        }
        self.ask_about_update_checks_soon(window, cx);
    }

    /// Put the "Check for updates?" question if it is still open. It waits a
    /// moment: the dialogs an unlock brings back open on a later tick, and
    /// the question must not end up stacked with them.
    fn ask_about_update_checks_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UPDATE_QUESTION_DELAY).await;
            this.update_in(cx, |this, window, cx| {
                this.ask_about_update_checks(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Never over the lock screen or another overlay: that one is waiting
    /// for the user, and the question can wait for the next unlock or start.
    fn ask_about_update_checks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_vault_locked(cx) || self.is_overlay_open(window, cx) {
            return;
        }
        let service = UpdateService::global(cx);
        if !service.update(cx, |service, cx| service.take_question(cx)) {
            return;
        }
        let view = cx.new(|_| UpdateConsentView);
        cx.subscribe_in(
            &view,
            window,
            |_, _, event: &UpdateConsentEvent, window, cx| match event {
                // close_dialog puts focus back where it was, often a terminal
                UpdateConsentEvent::Answered => window.close_dialog(cx),
            },
        )
        .detach();
        window.open_dialog(&mut *cx, move |dialog, _, _| {
            dialog_chrome(dialog).w(dialog_narrow()).child(view.clone())
        });
    }

    fn set_status(&mut self, msg: String, cx: &mut Context<Self>) {
        self.status = msg;
        self.status_clear_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            this.update(cx, |app, cx| {
                app.status.clear();
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_view.is_some() {
            self.settings_view = None;
            self.focus_handle.focus(window, cx);
            cx.notify();
        } else {
            self.open_settings_at(SettingsSection::Vault, window, cx);
        }
    }

    /// Open Settings on `section`. If it is already open, switch to that page
    /// instead of closing it.
    fn open_settings_at(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.settings_view.clone() {
            view.update(cx, |settings, cx| settings.show_section(section, cx));
            cx.notify();
            return;
        }
        self.command_palette = None;
        let sv = cx.new(|cx| SettingsView::new(self.vault_state.clone(), window, cx));
        sv.update(cx, |settings, cx| settings.show_section(section, cx));
        cx.subscribe_in(
            &sv,
            window,
            |this, _, event: &SettingsViewEvent, window, cx| match event {
                SettingsViewEvent::Close => {
                    this.settings_view = None;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }
                SettingsViewEvent::LockRequested => this.lock_vault(window, cx),
                SettingsViewEvent::RunSnippet(snippet_id) => {
                    let id = *snippet_id;
                    this.settings_view = None;
                    this.run_snippet_on_active_session(id, cx);
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }
            },
        )
        .detach();
        self.settings_view = Some(sv);
        cx.notify();
    }

    fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.is_some() {
            self.command_palette = None;
            self.focus_handle.focus(window, cx);
        } else {
            self.settings_view = None;
            let has_active_server = self.active_session_shell_handle(cx).is_some();
            let active_server_id: Option<Uuid> = self
                .tabs
                .get(self.active_tab)
                .and_then(|s| Uuid::parse_str(&s.read(cx).server_id).ok());
            let connected_ids: std::collections::HashSet<String> = self
                .tabs
                .iter()
                .map(|s| s.read(cx).server_id.clone())
                .collect();
            let vault_state = self.vault_state.clone();
            let palette = cx.new(|cx| {
                CommandPalette::new(
                    vault_state,
                    has_active_server,
                    active_server_id,
                    connected_ids,
                    window,
                    cx,
                )
            });
            cx.subscribe_in(
                &palette,
                window,
                |this, _, event: &CommandPaletteEvent, window, cx| {
                    match event {
                        CommandPaletteEvent::Close => {
                            this.command_palette = None;
                            this.focus_handle.focus(window, cx);
                            cx.notify();
                        }
                        CommandPaletteEvent::OpenServer(id) => {
                            this.command_palette = None;
                            this.open_server_by_id(*id, window, cx);
                            cx.notify();
                        }
                        CommandPaletteEvent::QuickConnect(target) => {
                            this.command_palette = None;
                            this.quick_connect(target, window, cx);
                            cx.notify();
                        }
                        CommandPaletteEvent::RunSnippet {
                            snippet_id,
                            server_id,
                        } => {
                            let snip = *snippet_id;
                            this.command_palette = None;
                            match server_id {
                                None => {
                                    this.run_snippet_on_active_session(snip, cx);
                                    this.focus_handle.focus(window, cx);
                                }
                                Some(srv) => {
                                    this.pending_snippet_for_server = Some((srv.to_string(), snip));
                                    this.open_server_by_id(*srv, window, cx);
                                    // Runs the snippet if the host was already
                                    // connected. Otherwise the Connected handler does.
                                    this.try_drain_pending_snippet(cx);
                                }
                            }
                            cx.notify();
                        }
                        CommandPaletteEvent::RunCommand(command) => {
                            this.command_palette = None;
                            this.focus_handle.focus(window, cx);
                            this.run_palette_command(*command, window, cx);
                            cx.notify();
                        }
                        // Only the left-source picker emits this.
                        CommandPaletteEvent::LeftSourcePicked(_) => {}
                    }
                },
            )
            .detach();
            self.command_palette = Some(palette);
        }
        cx.notify();
    }

    fn run_palette_command(
        &mut self,
        command: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            PaletteCommand::NewHost => self.show_server_form(FormMode::Add, window, cx),
            PaletteCommand::ImportHosts => self.show_import_dialog(window, cx),
            PaletteCommand::ImportConnections => self.begin_import_file(window, cx),
            PaletteCommand::OpenSettings => self.toggle_settings(window, cx),
            PaletteCommand::LockVault => self.lock_vault(window, cx),
            PaletteCommand::SetTheme(pref) => {
                crate::ui::settings::set_theme_preference(pref, window, cx)
            }
            PaletteCommand::CloseSession => {
                if self.showing_local {
                    self.close_local_or_leave(cx);
                } else {
                    self.close_tab(self.active_tab, cx);
                    // The palette had the focus; give it to the tab that is now shown.
                    self.set_active_tab(self.active_tab, window, cx);
                }
            }
            PaletteCommand::NewTerminal => self.open_extra_terminal(cx),
            PaletteCommand::ToggleSftpPane => self.toggle_sftp_pane(cx),
            PaletteCommand::ToggleSidebar => self.toggle_sidebar(cx),
            PaletteCommand::ToggleServerPanel => self.toggle_server_panel(window, cx),
            PaletteCommand::FocusFiles => {
                self.toggle_files_focus(window, cx);
            }
            PaletteCommand::ReconnectSession => {
                let Some(session) = self.tabs.get(self.active_tab) else {
                    return;
                };
                let session = session.clone();
                self.reconnect_session(&session, window, cx);
            }
            PaletteCommand::ChooseLeftSource => {
                let Some(session) = self.tabs.get(self.active_tab) else {
                    return;
                };
                let session = session.clone();
                self.show_left_source_picker(&session, window, cx);
            }
        }
    }

    /// Ask what the left file pane of `session` should show: this computer
    /// or another saved server.
    fn show_left_source_picker(
        &mut self,
        session: &Entity<ServerSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The list of hosts and their credentials are in the vault.
        if self.is_vault_locked(cx) {
            return;
        }
        if let Some(refusal) = session.read(cx).left_switch_refusal(cx) {
            self.set_status(refusal, cx);
            return;
        }
        let Ok(session_server_id) = Uuid::parse_str(&session.read(cx).server_id) else {
            return;
        };
        let connected_ids: std::collections::HashSet<String> = self
            .tabs
            .iter()
            .map(|s| s.read(cx).server_id.clone())
            .collect();

        self.settings_view = None;
        let vault_state = self.vault_state.clone();
        let palette = cx.new(|cx| {
            CommandPalette::new_left_source_picker(
                vault_state,
                session_server_id,
                connected_ids,
                window,
                cx,
            )
        });
        let session = session.downgrade();
        cx.subscribe_in(
            &palette,
            window,
            move |this, _, event: &CommandPaletteEvent, window, cx| {
                let choice = match event {
                    CommandPaletteEvent::Close => None,
                    CommandPaletteEvent::LeftSourcePicked(choice) => Some(*choice),
                    // The picker lists nothing that emits the other events.
                    _ => return,
                };
                this.command_palette = None;
                this.focus_handle.focus(window, cx);
                if let Some(choice) = choice {
                    this.open_peer(&session, choice, window, cx);
                }
                cx.notify();
            },
        )
        .detach();
        self.command_palette = Some(palette);
        cx.notify();
    }

    /// Put `choice` in the left file pane of `session`: this computer
    /// (`None`) or a saved server. The server gets a connection of its own,
    /// so it does not matter whether it also has a tab.
    fn open_peer(
        &mut self,
        session: &WeakEntity<ServerSession>,
        choice: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session_entity) = session.upgrade() else {
            return;
        };
        // The picker had the keys. They go to the pane the choice is about
        // and follow it from there: placeholder first, then the file list.
        session_entity.update(cx, |session, cx| session.focus_left_files(window, cx));
        let entry_id = choice.map(|id| id.to_string());
        if session_entity.read(cx).is_left_source(entry_id.as_deref()) {
            return;
        }
        // The pane may know the chosen host by the id it had before its team
        // vault was lost. It is the same host, and it is already shown.
        let shown = session_entity
            .read(cx)
            .left_source_entry()
            .and_then(|id| Uuid::parse_str(id).ok());
        let is_shown_under_old_id = match (shown, choice, self.vault_state.read(cx).manager()) {
            (Some(shown), Some(choice), Some(vault)) => vault.current_id(shown) == choice,
            _ => false,
        };
        if is_shown_under_old_id {
            return;
        }
        let Some(id) = choice else {
            session_entity.update(cx, |session, cx| session.use_local_left(cx));
            return;
        };
        let entry = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok());
        let Some(entry) = entry else { return };
        self.connect_with_prompt(
            entry,
            ConnectIntent::AttachLeft(session.clone()),
            window,
            cx,
        );
    }

    fn try_drain_pending_snippet(&mut self, cx: &mut Context<Self>) {
        let Some((server_id, snippet_id)) = self.pending_snippet_for_server.clone() else {
            return;
        };
        // The snippet is read from the vault; `resume_after_unlock` tries again.
        if self.is_vault_locked(cx) {
            return;
        }
        // The host's own tab, not the one in front: the user may have
        // switched tabs while it was connecting.
        let Some(idx) = self.tab_index_for_host(&server_id, cx) else {
            return;
        };
        let session = self.tabs[idx].clone();
        if session.read(cx).shell_handle(cx).is_none() {
            return;
        }
        self.pending_snippet_for_server = None;
        self.run_snippet_on_session(snippet_id, &session, cx);
    }

    /// The connect a snippet was queued for did not start, so the snippet
    /// must not run on some later connect to the same host.
    fn forget_pending_snippet(&mut self, server_id: Uuid) {
        let server_id = server_id.to_string();
        let is_for_host = self
            .pending_snippet_for_server
            .as_ref()
            .is_some_and(|(pending, _)| *pending == server_id);
        if is_for_host {
            self.pending_snippet_for_server = None;
        }
    }

    pub(crate) fn tab_index_for_host(&self, server_id: &str, cx: &App) -> Option<usize> {
        self.tabs
            .iter()
            .position(|session| session.read(cx).server_id == server_id)
    }

    fn active_session_shell_handle(&self, cx: &App) -> Option<gssh::ssh::shell::ShellHandle> {
        let session = self.tabs.get(self.active_tab)?;
        session.read(cx).shell_handle(cx)
    }

    fn run_snippet_on_active_session(&mut self, snippet_id: Uuid, cx: &mut Context<Self>) {
        let Some(session) = self.tabs.get(self.active_tab).cloned() else {
            tracing::warn!("snippet run requested but no session is in front");
            return;
        };
        self.run_snippet_on_session(snippet_id, &session, cx);
    }

    fn run_snippet_on_session(
        &mut self,
        snippet_id: Uuid,
        session: &Entity<ServerSession>,
        cx: &mut Context<Self>,
    ) {
        let Ok(server_id) = Uuid::parse_str(&session.read(cx).server_id) else {
            return;
        };
        let script = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.script_for_host(server_id, snippet_id));
        let Some(script) = script else {
            tracing::warn!(?snippet_id, "snippet not found for run");
            return;
        };
        let Some(shell) = session.read(cx).shell_handle(cx) else {
            tracing::warn!(
                ?snippet_id,
                "snippet run requested but the session has no shell"
            );
            return;
        };
        self.record_snippet_used(snippet_id, server_id, cx);
        send_script(shell, script, cx);
    }

    /// Run the host's startup snippet on the session that just connected.
    /// Every reconnect gets a fresh shell, so it runs again.
    fn run_startup_snippet(&mut self, session: &Entity<ServerSession>, cx: &mut Context<Self>) {
        let Ok(server_id) = Uuid::parse_str(&session.read(cx).server_id) else {
            return;
        };
        if self.is_vault_locked(cx) {
            let session = session.downgrade();
            if !self.sessions_owed_startup_snippet.contains(&session) {
                self.sessions_owed_startup_snippet.push(session);
            }
            return;
        }
        let startup = self.vault_state.read(cx).manager().and_then(|vm| {
            let snippet_id = vm.get_entry(server_id).ok()?.startup_snippet?;
            Some((snippet_id, vm.script_for_host(server_id, snippet_id)?))
        });
        let Some((snippet_id, script)) = startup else {
            return;
        };
        if !session.read(cx).conn_info.kind.uses_ssh() {
            return;
        }
        let Some(shell) = session.read(cx).shell_handle(cx) else {
            return;
        };

        tracing::info!(%server_id, %snippet_id, "running startup snippet");
        self.record_snippet_used(snippet_id, server_id, cx);
        send_script(shell, script, cx);
    }

    /// Give the keys to the terminal of the tab in front. `false` when there
    /// is no such terminal.
    fn focus_active_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.showing_local {
            let Some(handle) = self.local_terminal.read(cx).focus_handle(cx) else {
                return false;
            };
            handle.focus(window, cx);
            return true;
        }
        let Some(session) = self.tabs.get(self.active_tab) else {
            return false;
        };
        let terminal = session
            .read(cx)
            .active_terminal()
            .map(|terminal| terminal.read(cx).focus_handle(cx));
        let Some(terminal) = terminal else {
            return false;
        };
        terminal.focus(window, cx);
        true
    }

    fn set_active_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.showing_local = false;
        self.change_active_tab(idx, cx);

        if let Some(session) = self.tabs.get(idx) {
            let session = session.clone();
            self.workspace
                .update(cx, |workspace, cx| workspace.show_session(&session, cx));
            self.focus_front_tab(window, cx);
            if session.read(cx).pending_conflict.is_some() {
                self.open_conflict_dialog(session.clone(), cx);
            }
            // A question asked while another tab was in front.
            self.open_transfer_conflict_dialog(session.clone(), cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
    }

    /// Give the keys to the tab in front: its terminal, the field it waits
    /// on, or this view while it has neither. They must not stay on the tab
    /// that was in front before: its elements are no longer drawn, and gpui
    /// then hands every key to the window root, past the shortcuts here
    /// (Cmd+1 did nothing while the tab in front was still connecting).
    fn focus_front_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.tabs.get(self.active_tab).cloned();
        self.focused_tab = front.as_ref().map(|session| session.entity_id());
        match front.and_then(|session| session.read(cx).focus_target(cx)) {
            Some(target) => target.focus(window, cx),
            None => self.focus_handle.focus(window, cx),
        }
    }

    /// `focus_front_tab` for every way a tab can come to the front: a click
    /// in the sidebar, a closed tab, a host opened from the list. A dialog
    /// or an overlay keeps the keys until it closes.
    fn focus_front_tab_if_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.showing_local {
            let id = self.local_terminal.entity_id();
            if self.focused_tab == Some(id) || self.is_overlay_open(window, cx) {
                return;
            }
            self.focus_local_terminal(window, cx);
            return;
        }
        let front = self
            .tabs
            .get(self.active_tab)
            .map(|session| session.entity_id());
        if front == self.focused_tab || self.is_overlay_open(window, cx) {
            return;
        }
        self.focus_front_tab(window, cx);
    }

    fn focus_local_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focused_tab = Some(self.local_terminal.entity_id());
        match self.local_terminal.read(cx).focus_handle(cx) {
            Some(target) => target.focus(window, cx),
            None => self.focus_handle.focus(window, cx),
        }
    }

    /// Show the shortcut hints once the modifier has been held a moment, and
    /// hide them as soon as it is let go or joined by another one.
    fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Over the palette or the settings the hints would only shine through
        // the dimmed window.
        if !hints::is_hint_modifier(&event.modifiers) || self.is_overlay_open(window, cx) {
            self.hint_task = None;
            hints::set_shown(false, window, cx);
            return;
        }
        if self.hint_task.is_some() || hints::is_shown(cx) {
            return;
        }
        self.hint_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(hints::SHOW_DELAY).await;
            this.update_in(cx, |this, window, cx| {
                this.hint_task = None;
                hints::set_shown(true, window, cx);
            })
            .ok();
        }));
    }

    fn open_server_by_id(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok());
        let Some(entry) = entry else {
            self.forget_pending_snippet(id);
            return;
        };
        self.open_server(entry, window, cx);
    }

    /// Add this host's SFTP tab. Connects first when the host is not already
    /// open. A second request brings the existing SFTP tab forward.
    fn open_sftp_by_id(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok())
            .map(|entry| entry.kind);
        if let Some(kind) = kind.filter(|kind| !kind.uses_ssh()) {
            self.set_status(format!("{} hosts have no files.", kind.label()), cx);
            return;
        }
        let server_id = id.to_string();
        if let Some(idx) = self.tab_index_for_host(&server_id, cx) {
            self.showing_local = false;
            let session = self.tabs[idx].clone();
            self.workspace.update(cx, |workspace, cx| {
                workspace.open_doc(session, WorkKind::Sftp, cx)
            });
            self.change_active_tab(idx, cx);
            return;
        }
        let entry = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok());
        let Some(entry) = entry else {
            return;
        };
        self.showing_local = false;
        self.record_open(id, cx);
        self.connect_with_prompt(entry, ConnectIntent::OpenSftp, window, cx);
    }

    /// Add a numbered shell on this host. Connects first when the host is not
    /// already open. An open connection gets the next shell, unless the only
    /// tab so far is SFTP: then the existing shell comes forward as
    /// `{connection} - 1`.
    pub(crate) fn open_terminal_by_id(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok());
        let Some(entry) = entry else { return };
        if entry.kind.is_remote_desktop() {
            self.open_server(entry, window, cx);
            return;
        }
        let server_id = entry.id.to_string();
        if let Some(idx) = self.tab_index_for_host(&server_id, cx) {
            self.showing_local = false;
            let session = self.tabs[idx].clone();
            self.add_terminal_on_session(session, cx);
            self.change_active_tab(idx, cx);
            return;
        }
        self.connect_with_prompt(entry, ConnectIntent::OpenTab, window, cx);
    }

    /// Bring this connection's terminal tab forward. If that tab is already
    /// there, open the next numbered shell on the same connection.
    fn add_terminal_on_session(&mut self, session: Entity<ServerSession>, cx: &mut Context<Self>) {
        let had_terminal = self
            .workspace
            .read(cx)
            .has_session_kind(&session, WorkKind::Terminal);
        let shell_count = session.read(cx).shell_count();
        self.workspace.update(cx, |workspace, cx| {
            workspace.open_doc(session.clone(), WorkKind::Terminal, cx)
        });
        if had_terminal || shell_count == 0 {
            session.update(cx, |session, cx| session.open_extra_terminal(cx));
        }
    }

    /// Connect again to every host that was open when g-ssh last closed.
    fn reopen_tabs(&mut self, open_tabs: OpenTabs, window: &mut Window, cx: &mut Context<Self>) {
        if open_tabs.hosts.is_empty() {
            return;
        }
        tracing::info!(
            count = open_tabs.hosts.len(),
            "reopening the tabs of the last run"
        );
        for id in &open_tabs.hosts {
            let entry = self
                .vault_state
                .read(cx)
                .manager()
                .and_then(|vm| vm.get_entry(*id).ok());
            // Deleted since then, here or on another device.
            let Some(entry) = entry else {
                continue;
            };
            self.connect_with_prompt(entry, ConnectIntent::OpenTab, window, cx);
        }
        let front = open_tabs
            .active_host()
            .and_then(|id| self.tab_index_for_host(&id.to_string(), cx));
        match front {
            Some(idx) => self.change_active_tab(idx, cx),
            None => self.show_all_servers(cx),
        }
    }

    /// Connect to an address typed into the palette. A host that is already
    /// saved is opened as is; a new one is saved first (agent auth), so host
    /// key trust, recents and reconnect work the same as for any other host.
    fn quick_connect(&mut self, target: &SshTarget, window: &mut Window, cx: &mut Context<Self>) {
        // Every early return below leaves no session to take the focus the
        // palette had, so hand it back first.
        self.focus_handle.focus(window, cx);
        let Some(user) = target.user.clone() else {
            return;
        };
        let port = target.port.unwrap_or(22);
        let entries = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.list_entries().ok())
            .unwrap_or_default();

        if let Some(id) = find_saved_host(&entries, &user, &target.host, port) {
            self.open_server_by_id(id, window, cx);
            return;
        }

        // A jump host that is not saved has no credentials to connect with.
        // Going direct instead would be a different route than the one asked for.
        let jump_host = match &target.jump {
            None => None,
            Some(jump) => match find_saved_jump_host(&entries, jump) {
                Some(id) => Some(id),
                None => {
                    tracing::warn!(host = %target.host, jump = %jump, "quick connect: jump host is not saved");
                    self.set_status(
                        format!("Jump host \u{201C}{jump}\u{201D} is not saved. Add it first."),
                        cx,
                    );
                    return;
                }
            },
        };

        let entry = quick_connect_entry(user, target.host.clone(), port, jump_host);
        let result = self.vault_state.update(cx, |vs, cx| {
            let r = vs.manager_mut().map(|vm| vm.add_entry(entry.clone()));
            cx.notify();
            r
        });
        match result {
            Some(Ok(())) => {}
            Some(Err(e)) => {
                tracing::error!(?e, host = %entry.host, "quick connect: failed to save host");
                self.set_status(format!("Could not save {}: {e}", entry.host), cx);
                return;
            }
            None => return,
        }

        tracing::info!(host = %entry.host, user = %entry.username, port, "quick connect: host saved");
        let label = entry.label.clone();
        self.open_server(entry, window, cx);
        self.set_status(format!("Saved as {label}"), cx);
    }

    fn show_all_servers(&mut self, cx: &mut Context<Self>) {
        self.showing_local = false;
        self.workspace
            .update(cx, |workspace, cx| workspace.show_hosts(cx));
        self.change_active_tab(self.tabs.len(), cx);
    }

    /// Open the local shell as a tab, starting it the first time. A later
    /// click brings that same tab forward.
    fn show_local(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.local_terminal
            .update(cx, |local, cx| local.ensure_started(cx));
        let local = self.local_terminal.clone();
        self.workspace
            .update(cx, |workspace, cx| workspace.open_local(local, cx));
    }

    /// Close one local shell, or the local tab when it is the last. The last
    /// shell keeps running for the next visit.
    fn close_local_or_leave(&mut self, cx: &mut Context<Self>) {
        if self.local_terminal.read(cx).shell_count() > 1 {
            self.local_terminal
                .update(cx, |local, cx| local.close_active(cx));
        } else {
            self.workspace
                .update(cx, |workspace, cx| workspace.close_local(cx));
        }
    }

    /// Put open connections in the order the tab strip just landed on.
    /// Sessions the strip does not mention stay at the end.
    fn apply_tab_order(&mut self, order: &[Entity<ServerSession>], cx: &mut Context<Self>) {
        let mut next = Vec::with_capacity(self.tabs.len());
        for session in order {
            if self.tabs.iter().any(|tab| tab == session) && !next.iter().any(|tab| tab == session)
            {
                next.push(session.clone());
            }
        }
        for tab in &self.tabs {
            if !next.contains(tab) {
                next.push(tab.clone());
            }
        }
        if next.len() == self.tabs.len() && next.iter().zip(&self.tabs).all(|(a, b)| a == b) {
            return;
        }
        let active = self.tabs.get(self.active_tab).cloned();
        self.tabs = next;
        if let Some(active) = active {
            if let Some(idx) = self.tabs.iter().position(|tab| tab == &active) {
                self.active_tab = idx;
            }
        }
        self.sync_session_states(cx);
        self.remember_open_tabs(cx);
        cx.notify();
    }

    pub(crate) fn change_active_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        self.active_tab = idx;
        // A host rename or a closed background session refreshes this list
        // without taking the local terminal off the screen.
        if !self.showing_local {
            let active_id = self.tabs.get(idx).map(|s| s.read(cx).server_id.clone());
            self.sidebar
                .update(cx, |s, cx| s.set_active_server(active_id, cx));
        }
        self.sync_session_states(cx);
        self.remember_open_tabs(cx);
        cx.notify();
    }

    /// Every change of the tabs passes through `change_active_tab`, so this
    /// writes the file on each one. It is a few hundred bytes.
    fn remember_open_tabs(&self, cx: &App) {
        if self.tabs_owed_after_unlock.is_some() {
            return;
        }
        let open_tabs = OpenTabs {
            hosts: self
                .tabs
                .iter()
                .filter_map(|session| Uuid::parse_str(&session.read(cx).server_id).ok())
                .collect(),
            active: self.active_tab,
        };
        if let Err(e) = open_tabs.save() {
            tracing::warn!(?e, "failed to save the open tabs");
        }
    }

    /// Push each session's connection state to the sidebar and the all-servers
    /// grid, which show it next to the host.
    fn sync_session_states(&mut self, cx: &mut Context<Self>) {
        // In tab order, so the sidebar's OPEN zone does not reshuffle as
        // sessions come and go.
        let mut sessions: Vec<(String, HostStatus)> = Vec::with_capacity(self.tabs.len());
        let mut open_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        for s in &self.tabs {
            let sess = s.read(cx);
            let id = sess.server_id.clone();
            let status = if sess.browser.is_some() {
                HostStatus::Connected
            } else if sess.disconnected.is_some() || sess.has_connect_failure() {
                HostStatus::Disconnected
            } else {
                HostStatus::Connecting
            };
            sessions.push((id.clone(), status));
            open_ids.insert(id);
        }
        self.sidebar
            .update(cx, |s, cx| s.set_sessions(sessions, cx));
        self.servers_view
            .update(cx, |s, cx| s.set_connected_ids(open_ids, cx));
    }

    /// A host whose team vault was lost goes on under a new id. Move the
    /// open sessions over to it, or the host would show as closed in the
    /// lists and a click on it would connect a second time.
    fn follow_renamed_hosts(&mut self, cx: &mut Context<Self>) {
        let renamed: Vec<(Entity<ServerSession>, String)> = {
            let Some(vault) = self.vault_state.read(cx).manager() else {
                return;
            };
            self.tabs
                .iter()
                .filter_map(|session| {
                    let id = Uuid::parse_str(&session.read(cx).server_id).ok()?;
                    let current = vault.current_id(id);
                    (current != id).then(|| (session.clone(), current.to_string()))
                })
                .collect()
        };
        if renamed.is_empty() {
            return;
        }
        for (session, id) in renamed {
            tracing::info!(host = %id, "open session follows its host to a new id");
            session.update(cx, |session, _| session.server_id = id);
        }
        self.change_active_tab(self.active_tab, cx);
    }

    /// Persist the recency timestamp the sidebar uses to order recent hosts.
    /// Best-effort: a write failure is logged, never surfaced.
    fn record_open(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let result = self.vault_state.update(cx, |vs, cx| {
            let r = vs.manager_mut().map(|vm| vm.touch_entry_opened(id));
            cx.notify();
            r
        });
        if let Some(Err(e)) = result {
            tracing::warn!(?e, "failed to record host open time");
        }
        self.save_vault_soon(cx);
    }

    /// Write the small vault changes a moment after the last one.
    fn save_vault_soon(&mut self, cx: &mut Context<Self>) {
        self.vault_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(VAULT_SAVE_DELAY).await;
            this.update(cx, |this, cx| this.save_vault_now(cx)).ok();
        }));
    }

    fn save_vault_now(&mut self, cx: &mut Context<Self>) {
        self.vault_save_task = None;
        let result = self
            .vault_state
            .update(cx, |vs, _| vs.manager_mut().map(|vm| vm.save_pending()));
        if let Some(Err(e)) = result {
            tracing::warn!(?e, "failed to save the vault");
        }
    }

    /// Persist the per-server recency the command palette uses to surface
    /// recently-used snippets. Best-effort: a write failure is logged only.
    fn record_snippet_used(&mut self, snippet_id: Uuid, server_id: Uuid, cx: &mut Context<Self>) {
        let result = self.vault_state.update(cx, |vs, _| {
            let vm = vs.manager_mut()?;
            // A host's own snippet keeps no run history.
            vm.get_snippet(snippet_id).ok()?;
            Some(vm.touch_snippet_used(snippet_id, server_id))
        });
        if let Some(Err(e)) = result {
            tracing::warn!(?e, "failed to record snippet usage");
        }
    }

    fn open_server(&mut self, entry: ServerEntry, window: &mut Window, cx: &mut Context<Self>) {
        self.showing_local = false;
        let server_id = entry.id.to_string();

        // Bump recency (covers both opening fresh and re-activating an
        // existing tab) so the sidebar's RECENT zone reflects real usage.
        self.record_open(entry.id, cx);

        // The connection stays one. A second click brings its main tab
        // forward instead of opening another session. SFTP hosts open files.
        let kind = primary_work(entry.kind);
        if let Some(idx) = self.tab_index_for_host(&server_id, cx) {
            let session = self.tabs[idx].clone();
            self.workspace
                .update(cx, |workspace, cx| workspace.open_doc(session, kind, cx));
            self.change_active_tab(idx, cx);
            return;
        }

        let intent = match entry.kind {
            ConnectionKind::Sftp => ConnectIntent::OpenSftp,
            ConnectionKind::Ssh
            | ConnectionKind::Telnet
            | ConnectionKind::Rdp
            | ConnectionKind::Vnc => ConnectIntent::OpenTab,
        };
        self.connect_with_prompt(entry, intent, window, cx);
    }

    /// Resolve the host's credential, asking for a key passphrase when one
    /// is needed, then connect for `intent`.
    fn connect_with_prompt(
        &mut self,
        entry: ServerEntry,
        intent: ConnectIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if entry.kind == ConnectionKind::Telnet {
            if self.vault_state.read(cx).manager().is_none() {
                self.set_status("The vault is locked.".to_string(), cx);
                return;
            }
            if let ConnectIntent::Replace(old) = &intent {
                self.launch_replacement(
                    entry,
                    AuthCredential::Agent,
                    WorkKind::Terminal,
                    old,
                    window,
                    cx,
                );
                return;
            }
            self.launch_session(
                entry,
                AuthCredential::Agent,
                WorkKind::Terminal,
                None,
                window,
                cx,
            );
            return;
        }
        let credential = match self.vault_state.read(cx).manager() {
            Some(vm) => route::target_credential(vm, &entry),
            None => {
                if matches!(intent, ConnectIntent::OpenTab) {
                    self.forget_pending_snippet(entry.id);
                }
                self.set_status("The vault is locked.".to_string(), cx);
                return;
            }
        };
        let credential = match credential {
            Ok(credential) => credential,
            // The answer goes into the credential, so reconnects do not ask again.
            Err(CredentialIssue::Passphrase {
                key_name,
                pem,
                issue,
            }) => {
                self.show_passphrase_prompt(entry, intent, key_name, pem, issue, window, cx);
                return;
            }
            Err(CredentialIssue::KeyMissing) => {
                if matches!(intent, ConnectIntent::OpenTab) {
                    self.forget_pending_snippet(entry.id);
                }
                self.set_status(
                    "SSH key not found. Reassign it in Settings.".to_string(),
                    cx,
                );
                return;
            }
        };

        self.finish_connect(entry, credential, intent, window, cx);
    }

    /// The credential is in hand: open the tab, or attach the host to the
    /// left pane of the session that asked.
    fn finish_connect(
        &mut self,
        entry: ServerEntry,
        credential: AuthCredential,
        intent: ConnectIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = match intent {
            ConnectIntent::OpenTab => {
                self.launch_session(entry, credential, WorkKind::Terminal, None, window, cx);
                return;
            }
            ConnectIntent::OpenSftp => {
                self.launch_session(entry, credential, WorkKind::Sftp, None, window, cx);
                return;
            }
            ConnectIntent::Replace(old) => {
                let kind = primary_work(entry.kind);
                self.launch_replacement(entry, credential, kind, &old, window, cx);
                return;
            }
            ConnectIntent::AttachLeft(session) => session,
        };
        // The tab may have been closed while the passphrase dialog was up.
        let Some(session) = session.upgrade() else {
            return;
        };
        let route = match self.build_route(&entry, credential, cx) {
            Ok(route) => route,
            Err(message) => {
                tracing::warn!(host = %entry.label, message, "cannot build the left server's route");
                self.set_status(message, cx);
                return;
            }
        };
        // Asked again: a transfer may have started while the dialog was up.
        if let Some(refusal) = session.read(cx).left_switch_refusal(cx) {
            self.set_status(refusal, cx);
            return;
        }
        let info = connection_info(&entry);
        session.update(cx, |session, cx| session.connect_peer(info, route, cx));
    }

    /// Modal asking for an encrypted key's passphrase before connecting.
    /// The answer is checked against the PEM here, so a wrong one keeps the
    /// dialog open instead of failing at the server.
    fn show_passphrase_prompt(
        &mut self,
        entry: ServerEntry,
        intent: ConnectIntent,
        key_name: String,
        pem: Zeroizing<String>,
        issue: gssh::ssh::KeyIssue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = format!("{}@{}", entry.username, entry.host);
        let initial_error = matches!(issue, gssh::ssh::KeyIssue::WrongPassphrase)
            .then(|| "The saved passphrase no longer decrypts this key.".to_string());
        let view =
            cx.new(|cx| PassphrasePromptView::new(key_name, target, initial_error, window, cx));

        cx.subscribe_in(
            &view,
            window,
            move |this, view, event, window, cx| match event {
                PassphrasePromptEvent::Submitted(passphrase) => {
                    if gssh::ssh::check_key_passphrase(&pem, Some(passphrase.as_str())).is_some() {
                        view.update(cx, |v, cx| {
                            v.set_error("Wrong passphrase.".to_string(), cx);
                        });
                        return;
                    }
                    window.close_dialog(cx);
                    let credential = AuthCredential::PrivateKey {
                        pem: pem.clone(),
                        passphrase: Some(passphrase.clone()),
                    };
                    this.finish_connect(entry.clone(), credential, intent.clone(), window, cx);
                }
                PassphrasePromptEvent::Cancelled => {
                    if matches!(intent, ConnectIntent::OpenTab) {
                        this.forget_pending_snippet(entry.id);
                    }
                    window.close_dialog(cx);
                }
            },
        )
        .detach();

        let view_for_dialog = view.clone();
        window.open_dialog(&mut *cx, move |dialog, _, _| {
            dialog_chrome(dialog)
                .w(dialog_narrow())
                .child(view_for_dialog.clone())
        });
    }

    /// The path this session will connect over, with the credential for `entry` already
    /// resolved (and possibly prompted for) by the caller.
    fn build_route(
        &self,
        entry: &ServerEntry,
        credential: AuthCredential,
        cx: &App,
    ) -> Result<SshRoute, String> {
        // Bail rather than fall back: a route built without the vault would
        // quietly skip both the bastions and the proxy and dial the target
        // straight from this network.
        let vault = self.vault_state.read(cx);
        let Some(vm) = vault.manager() else {
            return Err("The vault is locked.".to_string());
        };
        route::route_for(vm, entry, credential)
    }

    fn launch_session(
        &mut self,
        entry: ServerEntry,
        credential: AuthCredential,
        kind: WorkKind,
        replacing: Option<Entity<ServerSession>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_telnet = entry.kind == ConnectionKind::Telnet;
        let is_rdp = entry.kind == ConnectionKind::Rdp;
        let telnet = if is_telnet {
            match self.telnet_target(&entry, cx) {
                Ok(target) => Some(target),
                Err(message) => {
                    tracing::warn!(host = %entry.label, message, "cannot build the telnet target");
                    self.forget_pending_snippet(entry.id);
                    self.set_status(message, cx);
                    return;
                }
            }
        } else {
            None
        };
        let route = if is_telnet {
            direct_route(&entry)
        } else if is_rdp {
            let gssh::ssh::AuthCredential::Password(password) = &credential else {
                self.forget_pending_snippet(entry.id);
                self.set_status("RDP needs a password.".to_string(), cx);
                return;
            };
            if let Some(message) = self.rdp_proxy_block(&entry, cx) {
                self.forget_pending_snippet(entry.id);
                self.set_status(message, cx);
                return;
            }
            desktop_route(&entry, password.clone(), None)
        } else if entry.kind == ConnectionKind::Vnc {
            // A host saved without a password signs in without one.
            let password = match &credential {
                AuthCredential::Password(password) => password.clone(),
                _ => Zeroizing::new(String::new()),
            };
            match self.vnc_proxy(&entry, cx) {
                Ok(proxy) => desktop_route(&entry, password, proxy),
                Err(message) => {
                    self.forget_pending_snippet(entry.id);
                    self.set_status(message, cx);
                    return;
                }
            }
        } else {
            match self.build_route(&entry, credential, cx) {
                Ok(route) => route,
                Err(message) => {
                    tracing::warn!(host = %entry.label, message, "cannot build the connection route");
                    self.forget_pending_snippet(entry.id);
                    self.set_status(message, cx);
                    return;
                }
            }
        };

        let conn_info = connection_info(&entry);
        // The file panes always start at the home folders. They used to reopen
        // whatever folder this host last showed, which meant a fresh open landed
        // somewhere the user did not choose.
        // The session keeps the forwards itself, so it can start the
        // auto-start ones again on every reconnect without the vault.
        let forwards = forward_runtimes(&entry);
        drop(entry);

        let file_associations = self.file_associations.clone();
        let session = cx.new(|cx| {
            ServerSession::start_connect(
                conn_info,
                route,
                telnet,
                forwards,
                file_associations,
                self.vault_state.clone(),
                cx,
            )
        });

        cx.subscribe_in(
            &session,
            window,
            |this, session_entity, event, window, cx| match event {
                ServerSessionEvent::StatusChanged(msg) => {
                    this.set_status(msg.clone(), cx);
                    this.sync_session_states(cx);
                }
                ServerSessionEvent::Connected { elapsed } => {
                    // Without a figure the status is cleared, so a stale message
                    // from before the connect does not stay up.
                    let status = match elapsed {
                        Some(elapsed) => connect_time_message(
                            session_entity.read(cx).conn_info.display_name(),
                            *elapsed,
                        ),
                        None => String::new(),
                    };
                    this.set_status(status, cx);
                    this.sync_session_states(cx);
                    this.try_drain_pending_snippet(cx);
                    this.run_startup_snippet(session_entity, cx);
                }
                ServerSessionEvent::ConflictDetected => {
                    let is_active = this.tabs.get(this.active_tab) == Some(session_entity);
                    // A dialog opened behind the lock screen would take focus from
                    // the password field. The conflict stays pending on the session
                    // and `resume_after_unlock` shows it.
                    if is_active && !this.is_vault_locked(cx) {
                        this.open_conflict_dialog(session_entity.clone(), cx);
                    }
                }
                ServerSessionEvent::TransferConflict => {
                    let is_active = this.tabs.get(this.active_tab) == Some(session_entity);
                    // Same as above: nothing may open behind the lock screen.
                    if is_active && !this.is_vault_locked(cx) {
                        this.open_transfer_conflict_dialog(session_entity.clone(), cx);
                    }
                }
                ServerSessionEvent::PickerRequested { extension, local } => {
                    if this.is_vault_locked(cx) {
                        this.picker_owed_after_unlock = Some((extension.clone(), local.clone()));
                    } else {
                        this.show_picker_for(extension.clone(), local.clone(), cx);
                    }
                }
                ServerSessionEvent::OsDetected(os) => {
                    let server_id = session_entity.read(cx).server_id.clone();
                    if let Ok(id) = Uuid::parse_str(&server_id) {
                        let os = os.clone();
                        let result = this.vault_state.update(cx, |vs, cx| {
                            let r = vs.manager_mut().map(|vm| vm.set_entry_os(id, os));
                            cx.notify();
                            r
                        });
                        if let Some(Err(e)) = result {
                            tracing::warn!(?e, "failed to persist detected OS");
                        }
                        this.save_vault_soon(cx);
                    }
                }
                ServerSessionEvent::HostKeyAccepted {
                    entry_id,
                    fingerprint,
                } => {
                    // The key belongs to the hop that presented it, which on a
                    // jumped session is often a bastion, not the tab's host.
                    if let Ok(id) = Uuid::parse_str(entry_id) {
                        let fingerprint = fingerprint.clone();
                        let result = this.vault_state.update(cx, |vs, cx| {
                            let r = vs
                                .manager_mut()
                                .map(|vm| vm.set_entry_host_key(id, fingerprint));
                            cx.notify();
                            r
                        });
                        if let Some(Err(e)) = result {
                            tracing::warn!(?e, "failed to persist trusted host key");
                        }
                    }
                }
                ServerSessionEvent::LeftSourcePickerRequested => {
                    this.show_left_source_picker(session_entity, window, cx);
                }
                ServerSessionEvent::ShowSftp => {
                    let session = session_entity.clone();
                    this.workspace.update(cx, |workspace, cx| {
                        workspace.open_doc(session, WorkKind::Sftp, cx);
                    });
                }
                ServerSessionEvent::ShowTerminal => {
                    let session = session_entity.clone();
                    this.workspace.update(cx, |workspace, cx| {
                        workspace.open_doc(session, WorkKind::Terminal, cx);
                    });
                }
                ServerSessionEvent::PathsChanged { local, remote } => {
                    let server_id = session_entity.read(cx).server_id.clone();
                    if let Ok(id) = Uuid::parse_str(&server_id) {
                        let (local, remote) = (local.clone(), remote.clone());
                        let result = this.vault_state.update(cx, |vs, _| {
                            vs.manager_mut()
                                .map(|vm| vm.set_entry_last_dirs(id, local, remote))
                        });
                        if let Some(Err(e)) = result {
                            tracing::warn!(?e, "failed to persist last SFTP folders");
                        }
                        this.save_vault_soon(cx);
                    }
                }
                ServerSessionEvent::TransferFinished {
                    name,
                    kind,
                    route,
                    outcome,
                } => {
                    this.notify_transfer_finished(
                        session_entity,
                        name,
                        *kind,
                        route.as_deref(),
                        outcome,
                        window,
                        cx,
                    );
                }
                ServerSessionEvent::ForwardFailed { id, name, reason } => {
                    this.notify_forward_failed(session_entity, id, name, reason, window, cx);
                }
                ServerSessionEvent::CloseRequested => {
                    if let Some(idx) = this.tabs.iter().position(|s| s == session_entity) {
                        this.close_tab(idx, cx);
                    }
                }
                ServerSessionEvent::ReconnectRequested => {
                    this.reconnect_session(session_entity, window, cx);
                }
                ServerSessionEvent::ConnectionStateChanged => {
                    this.sync_session_states(cx);
                    // A snippet queued for a host that could not be reached must
                    // not fire on some later connect the user no longer links to it.
                    let session = session_entity.read(cx);
                    let is_waiting_on_failed = session.has_connect_failure()
                        && this
                            .pending_snippet_for_server
                            .as_ref()
                            .is_some_and(|(server_id, _)| *server_id == session.server_id);
                    if is_waiting_on_failed {
                        this.pending_snippet_for_server = None;
                    }
                    cx.notify();
                }
                ServerSessionEvent::RunSnippet(snippet_id) => {
                    this.run_snippet_on_session(*snippet_id, session_entity, cx);
                }
                ServerSessionEvent::OpenAgentSettings => {
                    this.open_settings_at(SettingsSection::Agent, window, cx);
                }
                ServerSessionEvent::EditRequested { entry_id } => {
                    if let Ok(id) = Uuid::parse_str(entry_id) {
                        this.show_edit_form(id, window, cx);
                    }
                }
                ServerSessionEvent::PasswordAccepted { entry_id, password } => {
                    if let Ok(id) = Uuid::parse_str(entry_id) {
                        let result = this.vault_state.update(cx, |vs, cx| {
                            let r = vs
                                .manager_mut()
                                .map(|vm| vm.set_entry_password(id, password));
                            cx.notify();
                            r
                        });
                        if let Some(Err(e)) = result {
                            tracing::warn!(?e, "failed to save the new password");
                            this.set_status("Could not save the new password".to_string(), cx);
                        }
                    }
                }
            },
        )
        .detach();

        if let Some(old) = replacing {
            if self.install_in_place(&old, session.clone(), kind, window, cx) {
                return;
            }
        }

        self.tabs.push(session.clone());
        self.workspace
            .update(cx, |workspace, cx| workspace.open_doc(session, kind, cx));
        self.change_active_tab(self.tabs.len() - 1, cx);
    }

    /// Start a fresh connection in `old`'s tab when that tab is still open.
    /// Otherwise open the host the usual way.
    fn launch_replacement(
        &mut self,
        entry: ServerEntry,
        credential: AuthCredential,
        kind: WorkKind,
        old: &WeakEntity<ServerSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let replacing = old
            .upgrade()
            .filter(|old| self.tabs.iter().any(|tab| tab == old));
        if replacing.is_some() {
            self.launch_session(entry, credential, kind, replacing, window, cx);
            return;
        }
        // Closed while a passphrase dialog was up, or already replaced.
        let server_id = entry.id.to_string();
        if self.tab_index_for_host(&server_id, cx).is_some() {
            self.open_server(entry, window, cx);
        } else {
            self.launch_session(entry, credential, kind, None, window, cx);
        }
    }

    /// Swap `session` into `old`'s slot. The tab strip, the sidebar, and a
    /// split all keep their order. Returns false when `old` is no longer open,
    /// so the caller can append a new tab instead.
    fn install_in_place(
        &mut self,
        old: &Entity<ServerSession>,
        session: Entity<ServerSession>,
        kind: WorkKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(idx) = self.tabs.iter().position(|tab| tab == old) else {
            return false;
        };
        self.tabs[idx] = session.clone();
        let placed = self.workspace.update(cx, |workspace, cx| {
            workspace.replace_session(old, session, cx)
        });
        if !placed {
            let session = self.tabs[idx].clone();
            self.workspace
                .update(cx, |workspace, cx| workspace.open_doc(session, kind, cx));
        }
        old.update(cx, |old, cx| old.cleanup_before_close(cx));
        let was_front = self.active_tab == idx && !self.showing_local;
        self.sync_session_states(cx);
        if was_front {
            self.change_active_tab(idx, cx);
            if !self.is_overlay_open(window, cx) {
                self.focus_front_tab(window, cx);
            }
        } else {
            self.remember_open_tabs(cx);
            cx.notify();
        }
        true
    }

    /// Replace a dead session with a fresh connection to the same server.
    fn reconnect_session(
        &mut self,
        session: &Entity<ServerSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A fresh connection needs the entry from the vault. The tab stays
        // until the vault is open again, and `resume_after_unlock` retries it.
        if self.is_vault_locked(cx) {
            let session = session.downgrade();
            if !self.sessions_owed_reconnect.contains(&session) {
                self.sessions_owed_reconnect.push(session);
            }
            return;
        }

        let server_id = session.read(cx).server_id.clone();
        let Ok(id) = Uuid::parse_str(&server_id) else {
            return;
        };
        let entry = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok());
        let Some(entry) = entry else {
            self.forget_pending_snippet(id);
            if let Some(idx) = self.tabs.iter().position(|tab| tab == session) {
                self.close_tab(idx, cx);
            }
            return;
        };

        // Same tab, new connection. Closing it and opening another would put
        // the tab at the end of the strip.
        self.record_open(id, cx);
        self.connect_with_prompt(
            entry,
            ConnectIntent::Replace(session.downgrade()),
            window,
            cx,
        );
    }

    /// Report a finished transfer to the user when they are looking at another
    /// app: bounce the dock icon and post a system notification. All of a
    /// session's notifications share one tag, so a burst of finishing transfers
    /// replaces itself instead of stacking up a pile of banners.
    fn notify_transfer_finished(
        &self,
        session: &Entity<ServerSession>,
        name: &str,
        kind: TransferKind,
        route: Option<&str>,
        outcome: &TransferOutcome,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // Cancelling is something the user just did on purpose, and a visible
        // window already shows the result in the tasks popover.
        if window.is_window_active() || matches!(outcome, TransferOutcome::Canceled) {
            return;
        }

        let session = session.read(cx);
        let is_failed = matches!(outcome, TransferOutcome::Failed(_));
        let title = transfer_notification_title(kind, is_failed);
        let body = match outcome {
            TransferOutcome::Failed(error) => format!("{name}: {error}"),
            _ => format!(
                "{name} · {}",
                route.unwrap_or(session.conn_info.display_name())
            ),
        };
        let tag = format!("g-ssh.transfer.{}", session.server_id);

        window.request_attention();
        cx.show_system_notification(SystemNotification {
            tag: tag.into(),
            title: title.into(),
            body: body.into(),
            actions: Vec::new(),
        });
    }

    /// Report an auto-start forward failure when the app is in the background.
    /// The per-forward tag keeps separate failed forwards visible while replacing
    /// repeat failures for the same forward on later reconnects.
    fn notify_forward_failed(
        &self,
        session: &Entity<ServerSession>,
        id: &str,
        name: &str,
        reason: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if window.is_window_active() {
            return;
        }

        let session = session.read(cx);
        window.request_attention();
        cx.show_system_notification(SystemNotification {
            tag: format!("g-ssh.forward.{}.{}", session.server_id, id).into(),
            title: "Port forward failed".into(),
            body: format!("{name}: {reason} · {}", session.conn_info.display_name()).into(),
            actions: Vec::new(),
        });
    }

    /// The user just saved an edit to `id`. Sessions that could not connect
    /// because of that entry try again with the new settings.
    fn reconnect_failed_sessions(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let entry_id = id.to_string();
        let failed: Vec<_> = self
            .tabs
            .iter()
            .filter(|session| session.read(cx).has_connect_failure_for(&entry_id))
            .cloned()
            .collect();
        if failed.is_empty() {
            return;
        }
        // Reopening a session selects its new tab. An edit made from the
        // sidebar must not pull the user away from the tab they are on.
        let active_before = self
            .tabs
            .get(self.active_tab)
            .map(|session| session.read(cx).server_id.clone());
        for session in failed {
            self.reconnect_session(&session, window, cx);
        }
        let Some(active_before) = active_before else {
            self.show_all_servers(cx);
            return;
        };
        if let Some(idx) = self.tab_index_for_host(&active_before, cx) {
            self.change_active_tab(idx, cx);
        }
    }

    /// Let every open server session react to the machine waking up.
    fn retry_sessions_after_wake(&mut self, cx: &mut Context<Self>) {
        SyncService::global(cx).update(cx, |service, _| service.refresh_soon());
        for session in self.tabs.clone() {
            session.update(cx, |session, cx| session.retry_after_wake(cx));
        }
    }

    pub(crate) fn close_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        let new_active = active_tab_after_close(self.active_tab, idx, self.tabs.len());
        let session = self.tabs.remove(idx);
        self.workspace
            .update(cx, |workspace, cx| workspace.remove_session(&session, cx));
        session.update(cx, |s, cx| s.cleanup_before_close(cx));
        // The catalog may have opened the menu over a hidden workspace.
        if self.workspace.read(cx).is_showing_hosts() {
            self.change_active_tab(self.tabs.len(), cx);
            return;
        }
        // Closing the connection that was in front can reveal the local tab.
        if self.workspace.read(cx).focused_is_local() {
            self.showing_local = true;
            self.active_tab = new_active.min(self.tabs.len().saturating_sub(1));
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.show_local(cx));
            self.sync_session_states(cx);
            self.remember_open_tabs(cx);
            cx.notify();
            return;
        }
        if let Some(id) = self.workspace.read(cx).focused_host(cx) {
            if let Some(i) = self.tab_index_for_host(&id, cx) {
                self.change_active_tab(i, cx);
                return;
            }
        }
        self.change_active_tab(new_active, cx);
    }

    /// Ask what to do with the transfer the session's browser is holding back
    /// because its target name is taken. Does nothing when none is waiting.
    fn open_transfer_conflict_dialog(
        &mut self,
        session: Entity<ServerSession>,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = session.read(cx).browser.clone() else {
            return;
        };
        let Some(conflict) = browser.read(cx).pending_transfer_conflict().cloned() else {
            return;
        };
        let weak_browser = browser.downgrade();
        let wh = self.window_handle;
        cx.spawn(async move |_, cx| {
            cx.update_window(wh, |_, window, cx| {
                // Several conflicts announce themselves at once; the first
                // dialog asks about them one by one.
                if window.has_active_dialog(cx) {
                    return;
                }
                window.open_dialog(cx, move |dialog, _, cx| {
                    transfer_conflict_dialog(dialog, &conflict, &weak_browser, cx)
                });
            })
            .ok();
        })
        .detach();
    }

    fn open_conflict_dialog(&mut self, session: Entity<ServerSession>, cx: &mut Context<Self>) {
        let local = match session.read(cx).pending_conflict.clone() {
            Some(p) => p,
            None => return,
        };
        let weak_browser = session.read(cx).browser.as_ref().map(|b| b.downgrade());
        let weak_session = session.downgrade();
        let wh = self.window_handle;
        cx.spawn(async move |_, cx| {
            let Some(wb) = weak_browser else { return };
            cx.update_window(wh, |_, window, cx| {
                let filename = local
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_string();
                window.open_dialog(cx, move |dialog, _, _| {
                    let (lc, wb_c, ws_c) = (local.clone(), wb.clone(), weak_session.clone());
                    let (lr, wb_r, ws_r) = (local.clone(), wb.clone(), weak_session.clone());
                    let (lo, wb_o, ws_o) = (local.clone(), wb.clone(), weak_session.clone());
                    dialog_chrome(dialog).w(dialog_wide()).child(
                        v_flex()
                            .p(px(12.))
                            .gap(px(8.))
                            .child(
                                DialogHeader::new().child(
                                    DialogTitle::new()
                                        .child(format!("{filename} changed on the host")),
                                ),
                            )
                            .child(div().text_size(px(12.5)).child(format!(
                                "\"{filename}\" changed on the host while you were editing it here.",
                            )))
                            .child(
                                DialogFooter::new().child(
                                    DialogAction::new().child(
                                        h_flex()
                                            .gap_2()
                                            .child(
                                                Button::new("conflict-cancel")
                                                    .ghost()
                                                    .child("Cancel")
                                                    .on_click(move |_, window, cx| {
                                                        wb_c.update(cx, |b, cx| {
                                                            b.resolve_conflict_cancel(&lc, cx);
                                                        })
                                                        .ok();
                                                        ws_c.update(cx, |s, _| {
                                                            s.pending_conflict = None;
                                                        })
                                                        .ok();
                                                        window.close_dialog(cx);
                                                    }),
                                            )
                                            .child(
                                                Button::new("conflict-reload")
                                                    .child("Reload from host")
                                                    .on_click(move |_, window, cx| {
                                                        wb_r.update(cx, |b, cx| {
                                                            b.resolve_conflict_reload(
                                                                lr.clone(),
                                                                cx,
                                                            );
                                                        })
                                                        .ok();
                                                        ws_r.update(cx, |s, _| {
                                                            s.pending_conflict = None;
                                                        })
                                                        .ok();
                                                        window.close_dialog(cx);
                                                    }),
                                            )
                                            .child(
                                                Button::new("conflict-overwrite")
                                                    .primary()
                                                    .child("Overwrite on host")
                                                    .on_click(move |_, window, cx| {
                                                        wb_o.update(cx, |b, cx| {
                                                            b.resolve_conflict_overwrite(
                                                                lo.clone(),
                                                                cx,
                                                            );
                                                        })
                                                        .ok();
                                                        ws_o.update(cx, |s, _| {
                                                            s.pending_conflict = None;
                                                        })
                                                        .ok();
                                                        window.close_dialog(cx);
                                                    }),
                                            ),
                                    ),
                                ),
                            ),
                    )
                });
            })
            .ok();
        })
        .detach();
    }

    fn show_picker_for(&mut self, extension: String, local: PathBuf, cx: &mut Context<Self>) {
        let file_associations = self.file_associations.clone();
        let picker = cx.new(|cx| AppPicker::new(extension, local, file_associations, cx));
        cx.subscribe(&picker, |this, _, event: &AppPickerEvent, cx| {
            if let AppPickerEvent::OpenFailed(message) = event {
                this.set_status(message.clone(), cx);
            }
            let wh = this.window_handle;
            cx.spawn(async move |_, cx| {
                cx.update_window(wh, |_, window, cx| {
                    window.close_dialog(cx);
                })
                .ok();
            })
            .detach();
        })
        .detach();
        let wh = self.window_handle;
        cx.spawn(async move |_, cx| {
            cx.update_window(wh, |_, window, cx| {
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog_chrome(dialog).w(dialog_wide()).child(picker.clone())
                });
            })
            .ok();
        })
        .detach();
    }

    /// Return every left file pane that shows this host to this computer.
    fn drop_peer_for(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        for session in &self.tabs {
            session.update(cx, |session, cx| session.drop_peer_for(entry_id, cx));
        }
    }

    fn show_remove_dialog(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault_state.read(cx);
        let label = vault
            .manager()
            .and_then(|vm| vm.get_entry(id).ok())
            .map(|e| e.label.clone())
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| "this host".to_string());
        // Removing a bastion silently drops the jump-host link of every host
        // behind it, so name them before it happens.
        let behind = vault
            .manager()
            .map(|vm| vm.servers_using_jump_host(id))
            .unwrap_or_default();
        let jump_warning = (!behind.is_empty()).then(|| {
            format!(
                "Jump host for: {}. Those hosts will connect directly instead.",
                behind.join(", ")
            )
        });

        let weak = cx.weak_entity();

        window.open_dialog(&mut *cx, move |dialog, _window, cx| {
            let (weak2, label2) = (weak.clone(), label.clone());
            let jump_warning = jump_warning.clone();
            let warning_color = cx.theme().warning;
            dialog_chrome(dialog).w(dialog_narrow()).child(
                v_flex()
                    .p(px(12.))
                    .gap(px(8.))
                    .child(
                        DialogHeader::new()
                            .child(DialogTitle::new().child("Delete host")),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child(format!("Delete \"{}\"? This cannot be undone.", label2)),
                    )
                    .when_some(jump_warning, |el, warning| {
                        el.child(div().text_size(px(12.5)).text_color(warning_color).child(warning))
                    })
                    .child(
                        DialogFooter::new().child(
                            DialogAction::new().child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("cancel-remove")
                                            .ghost()
                                            .child("Cancel")
                                            .on_click(|_, window, cx| {
                                                window.close_dialog(cx);
                                            }),
                                    )
                                    .child(
                                        Button::new("confirm-remove")
                                            .danger()
                                            .child("Delete")
                                            .on_click(move |_, window, cx| {
                                                weak2
                                                    .update(cx, |this, inner_cx| {
                                                        // Close tab first so cleanup runs before
                                                        // the entry is gone from the vault.
                                                        let server_id_str = id.to_string();
                                                        this.drop_peer_for(&server_id_str, inner_cx);
                                                        if let Some(idx) = this
                                                            .tab_index_for_host(&server_id_str, inner_cx)
                                                        {
                                                            this.close_tab(idx, inner_cx);
                                                        }
                                                        let result = this.vault_state.update(
                                                            inner_cx,
                                                            |vs, cx| {
                                                                let r = vs.manager_mut().map(|vm| {
                                                                    vm.delete_entry(id)
                                                                });
                                                                cx.notify();
                                                                r
                                                            },
                                                        );
                                                        if let Some(Err(e)) = result {
                                                            tracing::error!(
                                                                ?e,
                                                                "failed to delete entry"
                                                            );
                                                            this.set_status(
                                                                format!("Could not delete the host: {e}"),
                                                                inner_cx,
                                                            );
                                                        }
                                                    })
                                                    .ok();
                                                window.close_dialog(cx);
                                            }),
                                    ),
                            ),
                        ),
                    ),
            )
        });
    }

    /// Dialog for importing hosts from ~/.ssh/config and PuTTY sessions.
    fn show_import_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| ImportView::new(self.vault_state.clone(), window, cx));

        cx.subscribe_in(
            &view,
            window,
            |this, _view, event, window, cx| match event {
                ImportViewEvent::Done {
                    added,
                    snippets_added,
                    keys_failed,
                    jumps_skipped,
                    save_error,
                } => {
                    window.close_dialog(cx);
                    // A failed save still leaves the hosts in the running vault.
                    // Say so, or the list and the status line disagree.
                    let hosts = plural(*added, "host");
                    let mut msg = match save_error {
                        Some(error) => format!(
                            "Imported {hosts}, but the vault could not be saved ({error}). \
                         They will be gone on restart."
                        ),
                        None => format!("Imported {hosts}."),
                    };
                    if *snippets_added > 0 {
                        msg.push_str(&format!(" {} added.", plural(*snippets_added, "snippet")));
                    }
                    if *keys_failed > 0 {
                        msg.push_str(&format!(
                            " {} could not be read. Set the credentials by hand.",
                            plural(*keys_failed, "key file")
                        ));
                    }
                    if *jumps_skipped > 0 {
                        msg.push_str(&format!(
                            " {} could not be linked. Those hosts connect directly.",
                            plural(*jumps_skipped, "ProxyJump")
                        ));
                    }
                    this.set_status(msg, cx);
                }
                ImportViewEvent::Cancelled => {
                    window.close_dialog(cx);
                }
            },
        )
        .detach();

        let view_for_dialog = view.clone();
        window.open_dialog(&mut *cx, move |dialog, _, _| {
            dialog_chrome(dialog)
                .w(dialog_wide())
                .child(view_for_dialog.clone())
        });
    }

    /// Ask for a password, then write a sealed export of `scope`.
    fn begin_export(&mut self, scope: ExportScope, window: &mut Window, cx: &mut Context<Self>) {
        let prepared = self.vault_state.read(cx).manager().map(|vm| {
            let title = export_heading(vm, scope);
            vm.export_bundle(scope).map(|bundle| (title, bundle))
        });
        let Some(prepared) = prepared else {
            self.set_status("Unlock the vault first.".into(), cx);
            return;
        };
        let (title, bundle) = match prepared {
            Ok(pair) => pair,
            Err(error) => {
                self.set_status(format!("Could not export: {error}"), cx);
                return;
            }
        };
        let count = bundle.host_count();
        if count == 0 {
            self.set_status("That folder has no connections to export.".into(), cx);
            return;
        }
        let file_name = export_file_name(&title);
        let detail = format!(
            "Seals {} into a file, including passwords and SSH keys. \
             Jump hosts those connections use are included.",
            plural(count, "connection")
        );
        let bundle = std::cell::RefCell::new(Some(bundle));
        let view = cx.new(|cx| {
            BundlePasswordView::new(
                format!("Export {title}"),
                detail,
                "Export",
                true,
                window,
                cx,
            )
        });
        cx.subscribe_in(
            &view,
            window,
            move |this, _, event, window, cx| match event {
                BundlePasswordEvent::Cancelled => window.close_dialog(cx),
                BundlePasswordEvent::Submitted(password) => {
                    let Some(bundle) = bundle.borrow_mut().take() else {
                        return;
                    };
                    let password = Zeroizing::new(password.as_str().to_owned());
                    window.close_dialog(cx);
                    this.write_sealed_export(
                        bundle,
                        file_name.clone(),
                        count,
                        password,
                        window,
                        cx,
                    );
                }
            },
        )
        .detach();
        let view_for_dialog = view.clone();
        window.open_dialog(&mut *cx, move |dialog, _, _| {
            dialog_chrome(dialog)
                .w(dialog_narrow())
                .child(view_for_dialog.clone())
        });
    }

    fn write_sealed_export(
        &mut self,
        bundle: gssh::vault::ExportBundle,
        file_name: String,
        count: usize,
        password: Zeroizing<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let handle = rfd::AsyncFileDialog::new()
                .set_file_name(&file_name)
                .add_filter("g-ssh export", &["json"])
                .save_file()
                .await;
            let Some(handle) = handle else {
                return;
            };
            let path = handle.path().to_path_buf();
            this.update_in(cx, |this, _, cx| {
                this.set_status("Sealing export…".into(), cx);
            })
            .ok();
            let (tx, rx) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let result = gssh::vault::write_export(&path, &password, &bundle);
                let _ = tx.try_send(result);
            });
            let Ok(result) = rx.recv().await else {
                return;
            };
            this.update_in(cx, |this, _, cx| {
                let message = match result {
                    Ok(()) => format!("Exported {}.", plural(count, "connection")),
                    Err(error) => format!("Could not export: {error}"),
                };
                this.set_status(message, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Pick a sealed export, then ask for its password and restore it.
    fn begin_import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.vault_state.read(cx).manager().is_none() {
            self.set_status("Unlock the vault first.".into(), cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let handle = rfd::AsyncFileDialog::new()
                .add_filter("g-ssh export", &["json"])
                .pick_file()
                .await;
            let Some(handle) = handle else {
                return;
            };
            let path = handle.path().to_path_buf();
            let loaded = cx
                .background_executor()
                .spawn(async move { std::fs::read(&path) })
                .await;
            this.update_in(cx, |this, window, cx| {
                let bytes = match loaded {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        this.set_status(format!("Could not read that file: {error}"), cx);
                        return;
                    }
                };
                if bytes.len() > gssh::vault::MAX_EXPORT_BYTES {
                    this.set_status("That file is too large to import.".into(), cx);
                    return;
                }
                if !gssh::vault::is_gssh_export(&bytes) {
                    this.set_status("That file is not a g-ssh export.".into(), cx);
                    return;
                }
                this.open_import_password(bytes, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn open_import_password(
        &mut self,
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| {
            BundlePasswordView::new(
                "Import connections".into(),
                "Enter the password that sealed this export.".into(),
                "Import",
                false,
                window,
                cx,
            )
        });
        cx.subscribe_in(
            &view,
            window,
            move |_this, view, event, window, cx| match event {
                BundlePasswordEvent::Cancelled => window.close_dialog(cx),
                BundlePasswordEvent::Submitted(password) => {
                    let bytes = bytes.clone();
                    let password = Zeroizing::new(password.as_str().to_owned());
                    let view = view.clone();
                    let (tx, rx) = async_channel::bounded(1);
                    std::thread::spawn(move || {
                        let result = gssh::vault::open_export(&password, &bytes);
                        let _ = tx.try_send(result);
                    });
                    cx.spawn_in(window, async move |this, cx| {
                        let Ok(result) = rx.recv().await else {
                            return;
                        };
                        this.update_in(cx, |this, window, cx| match result {
                            Ok(bundle) => {
                                window.close_dialog(cx);
                                this.finish_import(bundle, cx);
                            }
                            Err(gssh::vault::VaultError::InvalidPassword) => {
                                view.update(cx, |prompt, cx| {
                                    prompt.set_error("Wrong password.".into(), cx);
                                });
                            }
                            Err(error) => {
                                view.update(cx, |prompt, cx| {
                                    prompt.set_error(
                                        format!("Could not open that file: {error}"),
                                        cx,
                                    );
                                });
                            }
                        })
                        .ok();
                    })
                    .detach();
                }
            },
        )
        .detach();
        let view_for_dialog = view.clone();
        window.open_dialog(&mut *cx, move |dialog, _, _| {
            dialog_chrome(dialog)
                .w(dialog_narrow())
                .child(view_for_dialog.clone())
        });
    }

    fn finish_import(&mut self, bundle: gssh::vault::ExportBundle, cx: &mut Context<Self>) {
        let report = self.vault_state.update(cx, |state, cx| {
            let Some(vault) = state.manager_mut() else {
                return None;
            };
            let report = vault.import_bundle(bundle);
            cx.notify();
            Some(report)
        });
        let Some(report) = report else {
            self.set_status("Unlock the vault first.".into(), cx);
            return;
        };
        let mut message = format!("Imported {}.", plural(report.added, "connection"));
        if report.skipped > 0 {
            message.push_str(&format!(
                " {} already in the vault.",
                plural(report.skipped, "connection")
            ));
        }
        if report.keys_failed > 0 {
            message.push_str(&format!(
                " {} could not be read.",
                plural(report.keys_failed, "key")
            ));
        }
        if report.jumps_dropped > 0 {
            message.push_str(&format!(
                " {} left without a jump host.",
                plural(report.jumps_dropped, "connection")
            ));
        }
        if let Some(error) = report.save_error {
            message.push_str(&format!(
                " The vault could not be saved ({error}). They will be gone on restart."
            ));
        }
        self.set_status(message, cx);
    }

    /// Clone a server into a new entry (fresh id, "<label> copy"), so the user
    /// can tweak it without retyping. The ServersView observer refreshes the grid.
    fn duplicate_server(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let entry = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok());
        let Some(entry) = entry else { return };

        let mut copy = entry.clone();
        copy.id = Uuid::new_v4();
        // A host without a name is shown by its address, so its copy is too.
        let name = if entry.label.is_empty() {
            &entry.host
        } else {
            &entry.label
        };
        copy.label = format!("{name} copy");
        // A clone is a distinct host record: it has never connected, so drop
        // session-derived state that belongs to the original.
        copy.last_opened_at = None;
        copy.host_key_fingerprint = None;
        copy.os = None;
        copy.last_local_dir = None;
        copy.last_remote_dir = None;
        // Forwards come along, but a forward id addresses one vault row's rule;
        // two hosts must never carry the same one.
        for forward in copy.forwards.iter_mut() {
            forward.id = Uuid::new_v4();
        }

        let result = self.vault_state.update(cx, |vs, cx| {
            let r = vs.manager_mut().map(|vm| vm.add_entry(copy));
            cx.notify();
            r
        });
        if let Some(Err(e)) = result {
            tracing::error!(?e, "failed to duplicate server");
        }
    }

    /// Hand a host's just-saved forwards to its open session, if it has one.
    fn push_forwards_to_session(
        &mut self,
        id: Uuid,
        forwards: Vec<ForwardRuntime>,
        cx: &mut Context<Self>,
    ) {
        let target = id.to_string();
        let sessions: Vec<Entity<ServerSession>> = self
            .tabs
            .iter()
            .filter(|session| session.read(cx).server_id == target)
            .cloned()
            .collect();
        for session in sessions {
            let forwards = forwards.clone();
            session.update(cx, |session, cx| session.update_forwards(forwards, cx));
        }
    }

    /// A shared host is about to be saved with a key its team does not hold
    /// yet. Saving shares the key with every member, so the first Save only
    /// says so in the form; a second Save with the same key goes through.
    /// Returns whether the save has to wait.
    fn asks_before_sharing_key(
        &mut self,
        entry: &ServerEntry,
        form: &Entity<ServerFormView>,
        cx: &mut Context<Self>,
    ) -> bool {
        let shared = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vault| vault.key_shared_by_saving(entry));
        let Some((key_name, team)) = shared else {
            return false;
        };
        let gssh::vault::AuthMethod::PrivateKey { key_id } = entry.auth else {
            return false;
        };
        if self.key_share_asked == Some((entry.id, key_id)) {
            return false;
        }
        self.key_share_asked = Some((entry.id, key_id));
        let message = format!(
            "This host is shared with {team}. Saving also shares the key \"{key_name}\" there: \
             every member who sees the host will be able to use it. Press Save again to confirm."
        );
        form.update(cx, |form, cx| form.set_warning(message, cx));
        true
    }

    /// The dialog with the newer build's notes and its download.
    fn show_update_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(UpdateView::new);
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &UpdateViewEvent, window, cx| match event {
                UpdateViewEvent::Closed => {
                    window.close_dialog(cx);
                    this.focus_handle.focus(window, cx);
                }
            },
        )
        .detach();
        window.open_dialog(&mut *cx, move |dialog, _, _| {
            dialog_chrome(dialog).w(dialog_wide()).child(view.clone())
        });
    }

    /// The title bar's mark for a newer build: a soft accent chip with the
    /// version, or the percent while it downloads. `None` when there is
    /// nothing newer.
    fn render_update_mark(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let service = UpdateService::global(cx);
        let service = service.read(cx);
        let version = &service.release.as_ref()?.version;
        let text = match service.download {
            Download::Running { percent } => format!("Downloading {percent}%"),
            Download::Installing => "Installing\u{2026}".into(),
            Download::Idle | Download::Failed(_) => format!("Update {version}"),
        };
        let theme = cx.theme();
        let (bg, fg, hover_bg, active_bg) = (
            crate::theme::accent_soft(),
            theme.primary,
            crate::theme::accent_soft_press(),
            crate::theme::accent_soft_press(),
        );

        Some(
            h_flex()
                .id("titlebar-update")
                .flex_none()
                .h(px(22.))
                .px(px(8.))
                .gap(px(4.))
                .items_center()
                .rounded(px(4.))
                .bg(bg)
                .text_size(px(11.))
                .text_color(fg)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(move |s| s.bg(active_bg))
                .child(
                    Icon::empty()
                        .path("icons/download.svg")
                        .size(px(11.))
                        .text_color(fg),
                )
                .child(text)
                .on_click(cx.listener(|this, _, window, cx| this.show_update_dialog(window, cx))),
        )
    }

    fn render_sidebar_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tooltip = if Preferences::is_sidebar_shown(cx) {
            format!("Hide sidebar ({SIDEBAR_SHORTCUT})")
        } else {
            format!("Show sidebar ({SIDEBAR_SHORTCUT})")
        };
        let text = cx.theme().foreground;
        div()
            .id("titlebar-sidebar-toggle")
            .flex_none()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .text_color(cx.theme().muted_foreground)
            .cursor_pointer()
            .hover(move |s| s.bg(crate::theme::field()).text_color(text))
            .active(|s| s.bg(crate::theme::element_active()))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(Icon::empty().path("icons/panel-left.svg").size(px(16.)))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
    }

    fn show_edit_form(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok());
        let Some(entry) = entry else { return };
        let mode = FormMode::Edit {
            id: entry.id,
            created_at: entry.created_at,
        };
        self.show_server_form_with_entry(mode, Some(entry), window, cx);
    }

    fn show_server_form(&mut self, mode: FormMode, window: &mut Window, cx: &mut Context<Self>) {
        self.show_server_form_with_entry(mode, None, window, cx);
    }

    fn show_server_form_with_entry(
        &mut self,
        mode: FormMode,
        prefill: Option<ServerEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_add = matches!(mode, FormMode::Add);
        let form =
            cx.new(|cx| ServerFormView::new(mode, prefill, self.vault_state.clone(), window, cx));

        cx.subscribe_in(&form, window, move |this, form, event, window, cx| {
            match event {
                FormEvent::Saved(entry) => {
                    let id = entry.id;
                    if !is_add && this.asks_before_sharing_key(entry, form, cx) {
                        return;
                    }
                    let result = this.vault_state.update(cx, |vs, cx| {
                        cx.notify();
                        vs.manager_mut().map(|vm| {
                            if is_add {
                                vm.add_entry(entry.clone())
                            } else {
                                // The form does not know the detected OS, notes,
                                // recency or trusted host key; they come from
                                // the stored entry. The trusted key is kept only
                                // for the same host:port: a different address is
                                // a different server and must be confirmed again.
                                let mut entry = entry.clone();
                                if let Ok(stored) = vm.get_entry(id) {
                                    entry.os = stored.os;
                                    // The form has no notes field, so it
                                    // always sends `None`.
                                    entry.notes = stored.notes;
                                    entry.last_opened_at = stored.last_opened_at;
                                    // The last shown SFTP folders come from the
                                    // session, not from the form.
                                    entry.last_local_dir = stored.last_local_dir;
                                    entry.last_remote_dir = stored.last_remote_dir;
                                    // The form does not edit sidebar order.
                                    entry.sort_order = stored.sort_order;
                                    // Proxy routing is set in Settings, not in
                                    // the server form.
                                    entry.proxy = stored.proxy;
                                    if stored.host == entry.host && stored.port == entry.port {
                                        entry.host_key_fingerprint = stored.host_key_fingerprint;
                                    }
                                }
                                vm.update_entry(entry)
                            }
                        })
                    });
                    if let Some(Err(e)) = result {
                        // A rejected jump-host link lands here; the dialog stays
                        // open, so the reason has to be shown in it.
                        tracing::error!(?e, "failed to save vault entry");
                        let message = e.to_string();
                        form.update(cx, |form, cx| form.set_error(message, cx));
                        return;
                    }
                    // The form owns forwards, so a live session must not keep
                    // running rules the user just changed or deleted.
                    if !is_add {
                        let forwards = forward_runtimes(entry);
                        this.push_forwards_to_session(id, forwards, cx);
                    }
                    this.key_share_asked = None;
                    window.close_dialog(cx);
                    if is_add {
                        this.open_server_by_id(id, window, cx);
                    } else {
                        this.reconnect_failed_sessions(id, window, cx);
                    }
                }
                FormEvent::Cancelled => {
                    this.key_share_asked = None;
                    window.close_dialog(cx);
                }
            }
        })
        .detach();

        let form_for_dialog = form.clone();
        window.open_dialog(&mut *cx, move |dialog, _, _| {
            dialog_chrome(dialog)
                .p_0()
                .close_button(false)
                .bg(crate::theme::modal_surface())
                .w(dialog_form())
                .child(form_for_dialog.clone())
        });
        // A new host starts from its address; pasting `user@host:port` there
        // fills the user and the port too.
        if is_add {
            form.update(cx, |form, cx| form.focus_host(window, cx));
        }
    }

    /// Settings, the palette or a dialog sits on top of the main view.
    fn is_overlay_open(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.settings_view.is_some()
            || self.command_palette.is_some()
            || window.has_active_dialog(cx)
    }

    fn shortcut_close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        if self.showing_local {
            self.close_local_or_leave(cx);
            return;
        }
        if self.workspace.read(cx).focused_is_sftp() {
            self.workspace
                .update(cx, |workspace, cx| workspace.close_focused_sftp(cx));
            return;
        }
        let Some(session) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        let shell_count = session.read(cx).shell_count();
        if !crate::ui::terminal::tabs::close_last_shell_closes_connection(shell_count) {
            if let Some(ix) = session.read(cx).focused_shell() {
                session.update(cx, |session, cx| session.close_terminal(ix, cx));
            }
            return;
        }
        let idx = self.active_tab;
        self.close_tab(idx, cx);
    }

    fn shortcut_toggle_files_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) || self.showing_local {
            return;
        }
        self.toggle_files_focus(window, cx);
    }

    fn toggle_files_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.showing_local {
            return;
        }
        let Some(session) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        session.update(cx, |session, cx| session.toggle_files_focus(window, cx));
        if session.read(cx).shows_files() {
            self.workspace.update(cx, |workspace, cx| {
                workspace.open_doc(session, WorkKind::Sftp, cx)
            });
        } else {
            self.workspace.update(cx, |workspace, cx| {
                workspace.open_doc(session, WorkKind::Terminal, cx)
            });
        }
    }

    fn shortcut_new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        // Off macOS the chord is Ctrl+Shift+N, which is New Folder in a file
        // pane. Passing it on lets the pane's own key handler have it.
        if !cfg!(target_os = "macos") && self.is_file_pane_focused(window, cx) {
            cx.propagate();
            return;
        }
        self.open_extra_terminal(cx);
    }

    fn is_file_pane_focused(&self, window: &Window, cx: &App) -> bool {
        let Some(session) = self.tabs.get(self.active_tab) else {
            return false;
        };
        session
            .read(cx)
            .browser
            .as_ref()
            .is_some_and(|browser| browser.read(cx).has_focus(window, cx))
    }

    fn shortcut_toggle_sftp_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        self.toggle_sftp_pane(cx);
    }

    /// One more shell in the active session, over the connection it has.
    /// On the local terminal, one more shell on this computer.
    fn open_extra_terminal(&mut self, cx: &mut Context<Self>) {
        if self.showing_local {
            self.local_terminal
                .update(cx, |local, cx| local.open_shell(cx));
            return;
        }
        let Some(session) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        self.add_terminal_on_session(session, cx);
    }

    /// ⌘B: add this connection's SFTP tab, or return to the terminal when
    /// that tab is already in front.
    fn toggle_sftp_pane(&mut self, cx: &mut Context<Self>) {
        if self.showing_local {
            return;
        }
        let Some(session) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        if !session.read(cx).conn_info.kind.uses_ssh() {
            let label = session.read(cx).conn_info.kind.label();
            self.set_status(format!("{label} hosts have no files."), cx);
            return;
        }
        if !session.read(cx).has_files() {
            self.set_status("Files are not ready on this host yet.".to_string(), cx);
            return;
        }
        if self.workspace.read(cx).focused_is_sftp() {
            self.workspace.update(cx, |workspace, cx| {
                workspace.open_doc(session.clone(), WorkKind::Terminal, cx)
            });
            session.update(cx, |session, cx| {
                session.show_face(WorkKind::Terminal, cx);
            });
            return;
        }
        self.workspace.update(cx, |workspace, cx| {
            workspace.open_doc(session, WorkKind::Sftp, cx)
        });
    }

    fn shortcut_toggle_server_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        self.toggle_server_panel(window, cx);
    }

    fn toggle_server_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.showing_local {
            self.local_terminal
                .update(cx, |local, cx| local.toggle_panel(window, cx));
            return;
        }
        let Some(session) = self.tabs.get(self.active_tab) else {
            return;
        };
        session.update(cx, |session, cx| session.toggle_server_panel(window, cx));
    }

    fn shortcut_toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        self.toggle_sidebar(cx);
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        let is_shown = !Preferences::is_sidebar_shown(cx);
        Preferences::update(cx, |prefs| prefs.is_sidebar_shown = is_shown);
        cx.notify();
    }

    fn shortcut_next_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        let Some(next) = next_tab_index(self.active_tab, self.tabs.len()) else {
            return;
        };
        self.set_active_tab(next, window, cx);
    }

    fn shortcut_prev_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        let Some(prev) = prev_tab_index(self.active_tab, self.tabs.len()) else {
            return;
        };
        self.set_active_tab(prev, window, cx);
    }

    fn shortcut_activate_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_overlay_open(window, cx) {
            return;
        }
        if idx < self.tabs.len() {
            self.set_active_tab(idx, window, cx);
        }
    }

    fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(target_os = "macos")]
        let left_pad = if window.is_fullscreen() {
            px(8.)
        } else {
            // Native traffic lights do not zoom, so the clearance stays put
            // or a smaller interface would slide the title under them.
            gpui::px(80.)
        };
        #[cfg(not(target_os = "macos"))]
        let left_pad = px(6.);

        let theme = cx.theme();
        let bg_elevated = theme.title_bar;
        let text_muted = theme.muted_foreground;
        let text_placeholder = crate::theme::text_placeholder();
        let field = crate::theme::field();

        // Placed at the centre of the bar, whatever sits to its left and right.
        let palette_trigger = h_flex()
            .id("titlebar-palette-trigger")
            .absolute()
            .left(gpui::relative(0.5))
            .top(gpui::relative(0.5))
            .h(px(26.))
            .w(px(380.))
            .px(px(10.))
            .gap(px(8.))
            .items_center()
            .bg(field)
            .border_1()
            .border_color(crate::theme::border())
            .rounded(px(8.))
            .text_size(px(12.5))
            .text_color(text_placeholder)
            .cursor_pointer()
            .hover(|s| s.bg(crate::theme::element()).text_color(text_muted))
            .active(|s| s.bg(crate::theme::element_active()).text_color(text_muted))
            // The shortcut sits at the right. The same chip, hidden, sits at
            // the left, so the icon and the words land on the centre of the
            // box instead of beside a gap.
            .child(palette_shortcut_chip(true, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_center()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(13.))
                            .text_color(text_placeholder),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child("Go to host, snippet or command"),
                    ),
            )
            .child(palette_shortcut_chip(false, cx))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_command_palette(window, cx)));

        // Pull palette trigger up & left by half its size via negative margins.
        // `.occlude()` makes its hitbox opaque so clicks land on it instead of
        // falling through to the draggable title-bar region beneath it.
        let palette_trigger = palette_trigger.ml(px(-190.)).mt(px(-13.)).occlude();

        let update_mark = self.render_update_mark(cx);
        let sidebar_toggle = self.render_sidebar_toggle(cx);

        // Fills the space between "g-ssh" and the right edge. The palette
        // floats over its centre but `.occlude()`s itself, so the gaps on
        // either side of the palette remain grab handles.
        let drag_region = chrome::drag_region("titlebar-drag");

        #[cfg(not(target_os = "macos"))]
        let window_controls = chrome::window_controls(window);

        // The title bar and the sidebar are one surface, so no line under it.
        // The sidebar button comes right after the traffic lights on macOS.
        let bar = h_flex()
            .relative()
            .w_full()
            .h(chrome::title_bar_height())
            .pl(left_pad)
            .pr(px(6.))
            .gap(px(8.))
            .bg(bg_elevated)
            .items_center()
            .child(sidebar_toggle)
            .when(cfg!(not(target_os = "macos")), |bar| {
                bar.child(
                    div()
                        .text_size(px(12.))
                        .text_color(text_muted)
                        .child("g-ssh"),
                )
            })
            .child(drag_region)
            // Right of the drag region, which shrinks to make room: the
            // search field is placed on its own and does not move.
            .children(update_mark);

        // Window controls sit at the far right (Windows/Linux).
        #[cfg(not(target_os = "macos"))]
        let bar = bar.child(window_controls);

        // Palette is added last so it paints on top of the drag region.
        bar.child(palette_trigger)
    }

    fn render_active_tab(&self, cx: &App) -> AnyElement {
        if self.workspace.read(cx).is_showing_hosts() {
            self.servers_view
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element()
        } else {
            self.workspace.clone().into_any_element()
        }
    }
}

/// The key chip on the command box. `hidden` keeps its width so a second
/// copy can balance it from the other side.
fn palette_shortcut_chip(hidden: bool, cx: &App) -> AnyElement {
    let chip = if hints::is_shown(cx) {
        hints::badge(PALETTE_SHORTCUT).into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .px(px(5.))
            .py(px(1.))
            .rounded(px(4.))
            .bg(crate::theme::field())
            .text_size(px(10.5))
            .text_color(cx.theme().muted_foreground)
            .child(PALETTE_SHORTCUT)
            .into_any_element()
    };
    div()
        .when(hidden, |el| el.invisible())
        .child(chip)
        .into_any_element()
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focus_front_tab_if_changed(window, cx);
        let chrome = crate::theme::chrome();
        let panel = cx.theme().background;
        let border = crate::theme::border();
        let is_sidebar_shown = Preferences::is_sidebar_shown(cx);

        let title_bar = self.render_title_bar(window, cx);
        let active_body = self.render_active_tab(cx);
        let has_sessions = self.has_open_sessions(cx);
        let host_menu = self
            .sidebar
            .update(cx, |sidebar, cx| sidebar.render_host_menu(has_sessions, cx));

        // A short message from the last action floats over the bottom of the
        // working area for a few seconds.
        let toast = (!self.status.is_empty()).then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(16.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .max_w(px(480.))
                        .px(px(12.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(border)
                        .bg(crate::theme::card())
                        .shadow_md()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(cx.theme().foreground)
                        .child(self.status.clone()),
                )
        });

        v_flex()
            .size_full()
            .bg(chrome)
            .track_focus(&self.focus_handle)
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_action(cx.listener(|this, _: &ToggleSettings, window, cx| {
                this.toggle_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewConnection, window, cx| {
                this.show_server_form(FormMode::Add, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
                this.toggle_command_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewTerminal, window, cx| {
                this.shortcut_new_terminal(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleSftpPane, window, cx| {
                this.shortcut_toggle_sftp_pane(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.shortcut_toggle_sidebar(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleServerPanel, window, cx| {
                this.shortcut_toggle_server_panel(window, cx)
            }))
            .on_action(cx.listener(|this, _: &LockVault, window, cx| {
                this.lock_vault(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &CloseTab, window, cx| this.shortcut_close_tab(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleFilesFocus, window, cx| {
                this.shortcut_toggle_files_focus(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NextTab, window, cx| this.shortcut_next_tab(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PrevTab, window, cx| this.shortcut_prev_tab(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ActivateTab1, window, cx| {
                this.shortcut_activate_tab(0, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateTab2, window, cx| {
                this.shortcut_activate_tab(1, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateTab3, window, cx| {
                this.shortcut_activate_tab(2, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateTab4, window, cx| {
                this.shortcut_activate_tab(3, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateTab5, window, cx| {
                this.shortcut_activate_tab(4, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateTab6, window, cx| {
                this.shortcut_activate_tab(5, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateTab7, window, cx| {
                this.shortcut_activate_tab(6, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateTab8, window, cx| {
                this.shortcut_activate_tab(7, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateTab9, window, cx| {
                this.shortcut_activate_tab(8, window, cx)
            }))
            .child(title_bar)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .overflow_hidden()
                    // Cached like the hosts view: a terminal frame or a
                    // transfer tick redraws this view, and the sidebar has
                    // not changed. The handle stays outside that cache: its
                    // hover is a window refresh, which would not reach a
                    // cached child.
                    .when(is_sidebar_shown, |row| {
                        let width = Sidebar::laid_out_width(window, cx);
                        row.child(
                            div()
                                .id("sidebar-frame")
                                .relative()
                                .flex_none()
                                .w(px(width))
                                .h_full()
                                .on_drag_move(cx.listener(
                                    move |_, event: &DragMoveEvent<SidebarResize>, window, cx| {
                                        let width = event
                                            .drag(cx)
                                            .width_at(event.event.position.x.as_f32());
                                        if Sidebar::resize_to(width, window, cx) {
                                            cx.notify();
                                        }
                                    },
                                ))
                                .child(self.sidebar.clone().cached(
                                    StyleRefinement::default().w(px(width)).flex_none().h_full(),
                                ))
                                .child(sidebar_resize_handle(width)),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when(!is_sidebar_shown, |card| card.ml(px(8.)))
                            .mr(px(8.))
                            .mb(px(8.))
                            .rounded(px(crate::ui::PANEL_RADIUS))
                            .border_1()
                            .border_color(border)
                            .relative()
                            .bg(panel)
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(active_body),
                            )
                            .children(toast),
                    ),
            )
            .children(host_menu)
            .when_some(self.settings_view.as_ref(), |el, sv| el.child(sv.clone()))
            .when_some(self.command_palette.as_ref(), |el, sl| el.child(sl.clone()))
    }
}

/// Type a script into a shell. `{sleep 1}` and the other specials in
/// [`script_steps`] are handled here; the rest is keystrokes, and Enter is
/// pressed when the text would otherwise sit on the line.
fn send_script(shell: gssh::ssh::shell::ShellHandle, content: String, cx: &mut Context<AppView>) {
    let steps = script_steps(&content);
    cx.spawn(async move |_, cx| {
        for step in steps {
            match step {
                ScriptStep::Type(bytes) => shell.send_input(bytes).await,
                ScriptStep::Sleep(duration) => cx.background_executor().timer(duration).await,
            }
        }
    })
    .detach();
}

/// A new vault entry for a quick-connected host: named after the host, signed
/// in through the SSH agent, everything else left at its default.
fn quick_connect_entry(
    username: String,
    host: String,
    port: u16,
    jump_host: Option<Uuid>,
) -> ServerEntry {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    ServerEntry {
        id: Uuid::new_v4(),
        label: host.clone(),
        host,
        port,
        kind: gssh::vault::ConnectionKind::Ssh,
        username,
        auth: AuthMethod::Agent,
        notes: None,
        os: None,
        last_opened_at: None,
        host_key_fingerprint: None,
        last_remote_dir: None,
        last_local_dir: None,
        group: None,
        tags: Vec::new(),
        proxy: gssh::vault::ProxyChoice::Default,
        jump_host,
        forwards: Vec::new(),
        startup_snippet: None,
        snippets: Vec::new(),
        rdp: Default::default(),
        vnc: Default::default(),
        sort_order: 0,
        created_at: now,
        updated_at: now,
    }
}

/// The tab a host opens into. SFTP hosts open files; the others open a terminal.
fn primary_work(kind: ConnectionKind) -> WorkKind {
    match kind {
        ConnectionKind::Sftp => WorkKind::Sftp,
        ConnectionKind::Ssh
        | ConnectionKind::Telnet
        | ConnectionKind::Rdp
        | ConnectionKind::Vnc => WorkKind::Terminal,
    }
}

/// A route the session can store for a Telnet host. Nothing dials it: Telnet
/// has no SSH handshake, and the real target is a [`TelnetTarget`].
fn direct_route(entry: &ServerEntry) -> SshRoute {
    SshRoute {
        jumps: Vec::new(),
        target: SshHop {
            entry_id: entry.id.to_string(),
            label: entry.label.clone(),
            host: entry.host.clone(),
            port: entry.port,
            username: entry.username.clone(),
            credential: AuthCredential::Agent,
            expected_host_key: None,
        },
        proxy: None,
    }
}

/// A route the session stores for an RDP or VNC host. Each connect dials
/// from the password on the target, including a password retyped on the
/// error card. Only VNC dials through the proxy.
fn desktop_route(
    entry: &ServerEntry,
    password: Zeroizing<String>,
    proxy: Option<ResolvedProxy>,
) -> SshRoute {
    SshRoute {
        jumps: Vec::new(),
        target: SshHop {
            entry_id: entry.id.to_string(),
            label: entry.label.clone(),
            host: entry.host.clone(),
            port: entry.port,
            username: entry.username.clone(),
            credential: AuthCredential::Password(password),
            expected_host_key: None,
        },
        proxy,
    }
}

impl AppView {
    /// IronRDP dials the host itself, so a saved proxy would be skipped silently.
    fn rdp_proxy_block(&self, entry: &ServerEntry, cx: &App) -> Option<String> {
        let vault = self.vault_state.read(cx);
        let vm = vault.manager()?;
        route::resolved_proxy(vm, entry.id)
            .map(|_| "RDP dials the host directly, and this host uses a proxy.".to_string())
    }

    /// The proxy a VNC host is dialled through, like a Telnet host's.
    fn vnc_proxy(&self, entry: &ServerEntry, cx: &App) -> Result<Option<ResolvedProxy>, String> {
        let vault = self.vault_state.read(cx);
        let Some(vm) = vault.manager() else {
            return Err("The vault is locked.".to_string());
        };
        Ok(route::resolved_proxy(vm, entry.id))
    }

    fn telnet_target(&self, entry: &ServerEntry, cx: &App) -> Result<TelnetTarget, String> {
        let vault = self.vault_state.read(cx);
        let Some(vm) = vault.manager() else {
            return Err("The vault is locked.".to_string());
        };
        Ok(TelnetTarget {
            host: entry.host.clone(),
            port: entry.port,
            proxy: route::resolved_proxy(vm, entry.id),
        })
    }
}

/// What a session shows and logs about the host it is connected to.
fn connection_info(entry: &ServerEntry) -> Connection {
    Connection {
        id: entry.id.to_string(),
        name: entry.label.clone(),
        host: entry.host.clone(),
        port: entry.port,
        username: entry.username.clone(),
        kind: entry.kind,
        rdp: entry.rdp,
        vnc: entry.vnc,
    }
}

/// A host's saved forwards as the runtime list a session tracks. Each starts
/// out stopped: nothing is bound until the connection is up.
fn forward_runtimes(entry: &ServerEntry) -> Vec<ForwardRuntime> {
    entry
        .forwards
        .iter()
        .map(|forward| ForwardRuntime {
            spec: forward.spec(),
            name: forward.name.clone(),
            auto_start: forward.auto_start,
            state: ForwardState::Stopped { reason: None },
        })
        .collect()
}

fn transfer_notification_title(kind: TransferKind, is_failed: bool) -> &'static str {
    match (kind, is_failed) {
        (TransferKind::Upload, true) => "Upload failed",
        (TransferKind::Download, true) => "Download failed",
        (TransferKind::Copy, true) => "Copy failed",
        (TransferKind::Upload, false) => "Upload finished",
        (TransferKind::Download, false) => "Download finished",
        (TransferKind::Copy, false) => "Copy finished",
    }
}

/// While the dialog was open, tabs may have moved, a host may have reopened
/// in a new session, or a retry may have replaced the connection in place.
fn confirmed_session_index(
    session: EntityId,
    generation: u64,
    mut open: impl Iterator<Item = (EntityId, u64)>,
) -> Option<usize> {
    open.position(|current| current == (session, generation))
}

/// The active index after the tab at `closed` is removed from `tab_count`
/// tabs. The home view sits past the last tab and stays in front when it was.
fn active_tab_after_close(active: usize, closed: usize, tab_count: usize) -> usize {
    let remaining = tab_count - 1;
    if active >= tab_count {
        return remaining;
    }
    if active > closed {
        return active - 1;
    }
    // The last tab was in front and was closed: the one before it takes over.
    active.min(remaining.saturating_sub(1))
}

/// Tab to show after "next tab". The home view sits past the last tab
/// (`active >= tab_count`); from there the cycle enters at the first tab.
fn next_tab_index(active: usize, tab_count: usize) -> Option<usize> {
    if tab_count == 0 {
        return None;
    }
    if active >= tab_count {
        return Some(0);
    }
    Some((active + 1) % tab_count)
}

/// Tab to show after "previous tab". From the home view the cycle enters at
/// the last tab.
fn prev_tab_index(active: usize, tab_count: usize) -> Option<usize> {
    if tab_count == 0 {
        return None;
    }
    if active == 0 || active >= tab_count {
        return Some(tab_count - 1);
    }
    Some(active - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_notification_title_names_the_kind_and_the_end() {
        assert_eq!(
            transfer_notification_title(TransferKind::Copy, false),
            "Copy finished"
        );
        assert_eq!(
            transfer_notification_title(TransferKind::Copy, true),
            "Copy failed"
        );
        assert_eq!(
            transfer_notification_title(TransferKind::Upload, true),
            "Upload failed"
        );
        assert_eq!(
            transfer_notification_title(TransferKind::Download, false),
            "Download finished"
        );
    }

    #[test]
    fn close_confirmation_follows_the_original_session_but_never_a_replacement() {
        let target = EntityId::from(1);
        let other = EntityId::from(2);
        let replacement = EntityId::from(3);
        let resolve =
            |open: &[(EntityId, u64)]| confirmed_session_index(target, 1, open.iter().copied());

        assert_eq!(resolve(&[(target, 1), (other, 1)]), Some(0));
        assert_eq!(resolve(&[(other, 1), (target, 1)]), Some(1));
        assert_eq!(resolve(&[(other, 1)]), None);
        assert_eq!(resolve(&[(replacement, 1), (other, 1)]), None);
        assert_eq!(resolve(&[(target, 2), (other, 1)]), None);
    }

    #[test]
    fn closing_a_tab_from_the_home_view_stays_on_the_home_view() {
        assert_eq!(active_tab_after_close(3, 0, 3), 2);
        assert_eq!(active_tab_after_close(1, 0, 1), 0);
    }

    #[test]
    fn closing_a_tab_keeps_the_same_session_in_front() {
        assert_eq!(active_tab_after_close(2, 0, 3), 1);
        assert_eq!(active_tab_after_close(0, 2, 3), 0);
    }

    #[test]
    fn closing_the_tab_in_front_shows_its_neighbour() {
        assert_eq!(active_tab_after_close(1, 1, 3), 1);
        assert_eq!(active_tab_after_close(2, 2, 3), 1);
        assert_eq!(active_tab_after_close(0, 0, 1), 0);
    }

    #[test]
    fn tab_cycling_does_nothing_without_tabs() {
        assert_eq!(next_tab_index(0, 0), None);
        assert_eq!(prev_tab_index(0, 0), None);
    }

    #[test]
    fn tab_cycling_wraps_around() {
        assert_eq!(next_tab_index(0, 3), Some(1));
        assert_eq!(next_tab_index(2, 3), Some(0));
        assert_eq!(prev_tab_index(2, 3), Some(1));
        assert_eq!(prev_tab_index(0, 3), Some(2));
        assert_eq!(next_tab_index(0, 1), Some(0));
        assert_eq!(prev_tab_index(0, 1), Some(0));
    }

    #[test]
    fn tab_cycling_from_home_enters_at_the_ends() {
        assert_eq!(next_tab_index(3, 3), Some(0));
        assert_eq!(prev_tab_index(3, 3), Some(2));
    }

    #[test]
    fn sftp_hosts_open_the_file_face_and_ssh_hosts_open_a_terminal() {
        assert!(matches!(primary_work(ConnectionKind::Sftp), WorkKind::Sftp));
        assert!(matches!(
            primary_work(ConnectionKind::Ssh),
            WorkKind::Terminal
        ));
    }

    #[test]
    fn closing_one_of_several_shells_keeps_the_connection() {
        assert!(!crate::ui::terminal::tabs::close_last_shell_closes_connection(2));
        assert!(crate::ui::terminal::tabs::close_last_shell_closes_connection(1));
    }

    #[test]
    fn an_sftp_tab_keeps_the_connection_name() {
        assert_eq!(
            crate::ui::terminal::tabs::sftp_tab_label("mac@mac"),
            "mac@mac SFTP"
        );
    }
}
