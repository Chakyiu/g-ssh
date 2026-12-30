//! One row of numbered shell tabs for open connections and the local shell.
//! A connection's first shell is "{connection} - 1". SFTP is a tab on that
//! same row. A middle-click closes that shell, or the connection when it is
//! the last shell. Dropping a tab on another tab reorders the strip. Dropping
//! it on an edge splits that cell, so two different connections can sit side
//! by side.

use crate::ui::scale::px;
use gpui::prelude::*;
use gpui::{
    div, relative, AnyElement, App, Bounds, ClickEvent, Context, DragMoveEvent, Entity,
    EventEmitter, Hsla, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window,
};

use gpui_component::{
    h_flex,
    resizable::{h_resizable, resizable_panel, v_resizable, ResizableState},
    tooltip::Tooltip,
    v_flex, ActiveTheme as _, Icon, StyledExt as _,
};

use crate::theme;
use crate::ui::local::LocalTerminal;
use crate::ui::session::{DockEdge, LayoutNode, ServerSession, TermPane};
use crate::ui::terminal::tabs::{
    bounds_contain, close_last_shell_closes_connection, collapse_layout, dock_edge_at, first_pane,
    layout_contains, replace_leaf, sftp_tab_label, tab_insert_index, tab_insert_mark,
};
use crate::ui::terminal::view::TabColor;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkKind {
    Terminal,
    Sftp,
}

/// The tab the workspace just brought to the front.
pub(crate) enum FrontTab {
    Host(String),
    Local,
}

pub(crate) enum WorkspaceEvent {
    /// A tab came to the front.
    Activated(FrontTab),
    /// The last tab for this connection was closed.
    SessionUnused(Entity<ServerSession>),
    /// The local tab was closed and no other tab is in front.
    LocalDismissed,
    /// Connections in visual tab order, left to right across the grid.
    OrderChanged(Vec<Entity<ServerSession>>),
}

enum WorkBody {
    Session {
        session: Entity<ServerSession>,
        kind: WorkKind,
        surface: Entity<SurfaceView>,
    },
    Local(Entity<LocalTerminal>),
}

struct WorkDoc {
    body: WorkBody,
}

impl WorkDoc {
    fn session(&self) -> Option<&Entity<ServerSession>> {
        match &self.body {
            WorkBody::Session { session, .. } => Some(session),
            WorkBody::Local(_) => None,
        }
    }

    fn is_local(&self) -> bool {
        matches!(self.body, WorkBody::Local(_))
    }

    fn kind(&self) -> Option<WorkKind> {
        match &self.body {
            WorkBody::Session { kind, .. } => Some(*kind),
            WorkBody::Local(_) => None,
        }
    }

    fn is_sftp(&self) -> bool {
        self.kind() == Some(WorkKind::Sftp)
    }
}

/// Draws one face of a connection: the terminal, or the file browser.
struct SurfaceView {
    session: Entity<ServerSession>,
    kind: WorkKind,
}

impl SurfaceView {
    fn new(session: Entity<ServerSession>, kind: WorkKind, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        Self { session, kind }
    }

    /// Follow a connection that was replaced in the same tab.
    fn retarget(&mut self, session: Entity<ServerSession>, cx: &mut Context<Self>) {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        self.session = session;
        cx.notify();
    }
}

impl Render for SurfaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        self.session.update(cx, |session, cx| {
            session.render_surface_for(Some(kind), window, cx)
        })
    }
}

pub(crate) struct Workspace {
    docs: Vec<WorkDoc>,
    panes: Vec<TermPane>,
    layout: LayoutNode,
    focused_pane: usize,
    next_split_id: u64,
    dragging: Option<usize>,
    hover: Option<(usize, DockEdge)>,
    /// The tab under the pointer: connection doc, shell index, and whether
    /// the drop lands on its right half.
    tab_slot: Option<(usize, usize, bool)>,
    show_hosts: bool,
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

impl Workspace {
    pub(crate) fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            docs: Vec::new(),
            panes: vec![TermPane {
                tabs: Vec::new(),
                active: 0,
            }],
            layout: LayoutNode::Pane(0),
            focused_pane: 0,
            next_split_id: 1,
            dragging: None,
            hover: None,
            tab_slot: None,
            show_hosts: true,
        }
    }

    pub(crate) fn is_showing_hosts(&self) -> bool {
        self.show_hosts || self.docs.is_empty()
    }

    /// The host of the tab in front, when a connection is on screen.
    pub(crate) fn focused_host(&self, cx: &App) -> Option<String> {
        let ix = self.shown(self.current_pane())?;
        let session = self.docs.get(ix)?.session()?;
        Some(session.read(cx).server_id.clone())
    }

    /// The local shell's tab is the one in front.
    pub(crate) fn focused_is_local(&self) -> bool {
        self.shown(self.current_pane())
            .and_then(|ix| self.docs.get(ix))
            .is_some_and(|doc| doc.is_local())
    }

    /// The SFTP tab of a connection is the one in front.
    pub(crate) fn focused_is_sftp(&self) -> bool {
        self.shown(self.current_pane())
            .and_then(|ix| self.docs.get(ix))
            .is_some_and(|doc| doc.is_sftp())
    }

    /// This connection already has a tab of `kind`.
    pub(crate) fn has_session_kind(&self, session: &Entity<ServerSession>, kind: WorkKind) -> bool {
        self.find_doc_kind(session, kind).is_some()
    }

    pub(crate) fn show_hosts(&mut self, cx: &mut Context<Self>) {
        self.show_hosts = true;
        cx.notify();
    }

    /// Add a tab for this connection. Terminal and SFTP are separate tabs on
    /// the same row and share the one SSH connection. A second request for a
    /// kind that is already open brings that tab forward.
    pub(crate) fn open_doc(
        &mut self,
        session: Entity<ServerSession>,
        kind: WorkKind,
        cx: &mut Context<Self>,
    ) {
        self.show_hosts = false;
        if let Some(ix) = self.find_doc_kind(&session, kind) {
            self.activate_doc(ix, cx);
            return;
        }
        let surface = cx.new(|cx| SurfaceView::new(session.clone(), kind, cx));
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let ix = self.docs.len();
        self.docs.push(WorkDoc {
            body: WorkBody::Session {
                session: session.clone(),
                kind,
                surface,
            },
        });
        let pane = self.current_pane();
        if let Some(slot) = self.panes.get_mut(pane) {
            slot.tabs.push(ix);
            slot.active = ix;
        }
        self.focused_pane = pane;
        self.show_doc_face(ix, cx);
        self.emit_activated(ix, cx);
        cx.notify();
    }

    /// Open the local shell as a tab beside the connections. A second request
    /// brings the existing tab forward. Closing it leaves the shell running.
    pub(crate) fn open_local(&mut self, local: Entity<LocalTerminal>, cx: &mut Context<Self>) {
        self.show_hosts = false;
        if let Some(ix) = self.docs.iter().position(|doc| doc.is_local()) {
            self.activate_doc(ix, cx);
            return;
        }
        cx.observe(&local, |_, _, cx| cx.notify()).detach();
        let ix = self.docs.len();
        self.docs.push(WorkDoc {
            body: WorkBody::Local(local),
        });
        let pane = self.current_pane();
        if let Some(slot) = self.panes.get_mut(pane) {
            slot.tabs.push(ix);
            slot.active = ix;
        }
        self.focused_pane = pane;
        self.emit_activated(ix, cx);
        cx.notify();
    }

    /// Take the local tab out of the strip. The shell itself stays up.
    pub(crate) fn close_local(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.docs.iter().position(|doc| doc.is_local()) {
            self.close_doc(ix, true, cx);
        }
    }

    /// Take the local tab out without telling the app. Used when the view is
    /// being cleared.
    pub(crate) fn dismiss_local(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.docs.iter().position(|doc| doc.is_local()) {
            self.close_doc(ix, false, cx);
        }
    }

    /// Bring a connection's tab forward. The file browser stays in front when
    /// that is what this cell is already showing.
    pub(crate) fn show_session(&mut self, session: &Entity<ServerSession>, cx: &mut Context<Self>) {
        if let Some(ix) = self.shown(self.current_pane()) {
            if self.docs.get(ix).and_then(WorkDoc::session) == Some(session) {
                self.show_hosts = false;
                cx.notify();
                return;
            }
        }
        let terminal = self.docs.iter().position(|doc| {
            matches!(
                &doc.body,
                WorkBody::Session {
                    session: found,
                    kind: WorkKind::Terminal,
                    ..
                } if found == session
            )
        });
        let any = self
            .docs
            .iter()
            .position(|doc| doc.session() == Some(session));
        if let Some(ix) = terminal.or(any) {
            self.activate_doc(ix, cx);
        }
    }

    /// Point every tab of `old` at `new` and leave those tabs where they are.
    /// A retry builds a fresh connection; appending it would move the tab to
    /// the end of the strip.
    pub(crate) fn replace_session(
        &mut self,
        old: &Entity<ServerSession>,
        new: Entity<ServerSession>,
        cx: &mut Context<Self>,
    ) -> bool {
        let old_id = old.entity_id();
        let mut replaced = false;
        for doc in &mut self.docs {
            let WorkBody::Session {
                session, surface, ..
            } = &mut doc.body
            else {
                continue;
            };
            if session.entity_id() != old_id {
                continue;
            }
            *session = new.clone();
            surface.update(cx, |view, cx| view.retarget(new.clone(), cx));
            cx.observe(&new, |_, _, cx| cx.notify()).detach();
            replaced = true;
        }
        if replaced {
            cx.notify();
        }
        replaced
    }

    pub(crate) fn remove_session(
        &mut self,
        session: &Entity<ServerSession>,
        cx: &mut Context<Self>,
    ) {
        let indexes: Vec<usize> = self
            .docs
            .iter()
            .enumerate()
            .filter(|(_, doc)| doc.session() == Some(session))
            .map(|(ix, _)| ix)
            .collect();
        for ix in indexes.into_iter().rev() {
            self.close_doc(ix, false, cx);
        }
    }

    fn find_doc_kind(&self, session: &Entity<ServerSession>, kind: WorkKind) -> Option<usize> {
        self.docs
            .iter()
            .position(|doc| doc.session() == Some(session) && doc.kind() == Some(kind))
    }

    fn current_pane(&self) -> usize {
        if layout_contains(&self.layout, self.focused_pane) {
            self.focused_pane
        } else {
            first_pane(&self.layout)
        }
    }

    fn shown(&self, pane: usize) -> Option<usize> {
        let pane = self.panes.get(pane)?;
        if pane.tabs.contains(&pane.active) {
            Some(pane.active)
        } else {
            pane.tabs.first().copied()
        }
    }

    fn pane_for(&self, doc: usize) -> Option<usize> {
        self.panes.iter().position(|pane| pane.tabs.contains(&doc))
    }

    fn activate_doc(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(pane) = self.pane_for(ix) else {
            return;
        };
        if let Some(slot) = self.panes.get_mut(pane) {
            slot.active = ix;
        }
        self.focused_pane = pane;
        self.show_hosts = false;
        self.show_doc_face(ix, cx);
        self.emit_activated(ix, cx);
        cx.notify();
    }

    fn show_doc_face(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(doc) = self.docs.get(ix) else {
            return;
        };
        let WorkBody::Session { session, kind, .. } = &doc.body else {
            return;
        };
        let session = session.clone();
        let kind = *kind;
        session.update(cx, |session, cx| session.show_face(kind, cx));
    }

    fn emit_activated(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(doc) = self.docs.get(ix) else {
            return;
        };
        let front = match &doc.body {
            WorkBody::Local(_) => FrontTab::Local,
            WorkBody::Session { session, .. } => FrontTab::Host(session.read(cx).server_id.clone()),
        };
        cx.emit(WorkspaceEvent::Activated(front));
    }

    /// Tell the app which tab is in front after the local one was closed.
    fn emit_front(&mut self, cx: &mut Context<Self>) {
        if self.show_hosts || self.docs.is_empty() {
            cx.emit(WorkspaceEvent::LocalDismissed);
            return;
        }
        let Some(ix) = self.shown(self.current_pane()) else {
            cx.emit(WorkspaceEvent::LocalDismissed);
            return;
        };
        self.emit_activated(ix, cx);
    }

    fn close_doc(&mut self, ix: usize, tell_app: bool, cx: &mut Context<Self>) {
        if ix >= self.docs.len() {
            return;
        }
        let closing_local = self.docs[ix].is_local();
        let session = self.docs[ix].session().cloned();
        self.forget_doc_index(ix);
        self.docs.remove(ix);
        if self.docs.is_empty() {
            self.show_hosts = true;
        }
        if tell_app {
            if let Some(session) = session {
                if !self.docs.iter().any(|doc| doc.session() == Some(&session)) {
                    cx.emit(WorkspaceEvent::SessionUnused(session));
                }
            }
            if closing_local {
                self.emit_front(cx);
            }
        }
        if let Some(front) = self.shown(self.current_pane()) {
            self.show_doc_face(front, cx);
        }
        cx.notify();
    }

    fn forget_doc_index(&mut self, closed: usize) {
        for pane in &mut self.panes {
            pane.tabs = pane
                .tabs
                .iter()
                .filter_map(|ix| {
                    if *ix == closed {
                        None
                    } else if *ix > closed {
                        Some(ix - 1)
                    } else {
                        Some(*ix)
                    }
                })
                .collect();
            if !pane.tabs.contains(&pane.active) {
                pane.active = pane.tabs.first().copied().unwrap_or(0);
            }
        }
        let layout = std::mem::replace(&mut self.layout, LayoutNode::Pane(0));
        self.layout = collapse_layout(layout, &self.panes);
        if !layout_contains(&self.layout, self.focused_pane) {
            self.focused_pane = first_pane(&self.layout);
        }
    }

    fn detach_doc(&mut self, ix: usize) {
        for pane in &mut self.panes {
            pane.tabs.retain(|tab| *tab != ix);
            if !pane.tabs.contains(&pane.active) {
                pane.active = pane.tabs.first().copied().unwrap_or(0);
            }
        }
    }

    fn collapse(&mut self) {
        let layout = std::mem::replace(&mut self.layout, LayoutNode::Pane(0));
        self.layout = collapse_layout(layout, &self.panes);
        if !layout_contains(&self.layout, self.focused_pane) {
            self.focused_pane = first_pane(&self.layout);
        }
    }

    /// `at` is the tab under the pointer and whether the drop is on its right
    /// half. `None` puts the tab at the end of the cell.
    fn move_into(
        &mut self,
        ix: usize,
        target: usize,
        at: Option<(usize, bool)>,
        cx: &mut Context<Self>,
    ) {
        self.dragging = None;
        self.hover = None;
        self.tab_slot = None;
        if ix >= self.docs.len() || self.panes.get(target).is_none() {
            cx.notify();
            return;
        }
        // A drop on the strip's empty space, or on the tab being dragged,
        // only brings that tab forward.
        if at.is_some_and(|(at_ix, _)| at_ix == ix)
            || (at.is_none() && self.pane_for(ix) == Some(target))
        {
            self.activate_doc(ix, cx);
            return;
        }
        self.detach_doc(ix);
        self.collapse();
        if !layout_contains(&self.layout, target) {
            self.adopt(ix);
            self.show_hosts = false;
            self.emit_order(cx);
            self.emit_activated(ix, cx);
            cx.notify();
            return;
        }
        if let Some(pane) = self.panes.get_mut(target) {
            let (before, after) = match at {
                Some((id, after)) => (Some(id), after),
                None => (None, false),
            };
            let pos = tab_insert_index(&pane.tabs, before, after);
            pane.tabs.insert(pos, ix);
            pane.active = ix;
        }
        self.focused_pane = target;
        self.show_hosts = false;
        self.emit_order(cx);
        self.emit_activated(ix, cx);
        cx.notify();
    }

    fn emit_order(&self, cx: &mut Context<Self>) {
        cx.emit(WorkspaceEvent::OrderChanged(self.session_order()));
    }

    /// Connections in the order the tab strips read, first cell first.
    fn session_order(&self) -> Vec<Entity<ServerSession>> {
        let mut docs = Vec::new();
        walk_docs(&self.layout, &self.panes, &mut docs);
        let mut sessions = Vec::new();
        for ix in docs {
            let Some(session) = self.docs.get(ix).and_then(|doc| doc.session().cloned()) else {
                continue;
            };
            if !sessions.contains(&session) {
                sessions.push(session);
            }
        }
        sessions
    }

    fn adopt(&mut self, ix: usize) {
        let pane = self.current_pane();
        if let Some(slot) = self.panes.get_mut(pane) {
            if !slot.tabs.contains(&ix) {
                slot.tabs.push(ix);
            }
            slot.active = ix;
        }
        self.focused_pane = pane;
    }

    fn dock_on_edge(&mut self, ix: usize, target: usize, edge: DockEdge, cx: &mut Context<Self>) {
        self.dragging = None;
        self.hover = None;
        self.tab_slot = None;
        let alone = self
            .panes
            .get(target)
            .is_some_and(|pane| pane.tabs.len() == 1 && pane.tabs.first() == Some(&ix));
        if ix >= self.docs.len() || self.docs.len() < 2 || alone {
            cx.notify();
            return;
        }
        self.detach_doc(ix);
        self.collapse();
        if !layout_contains(&self.layout, target) {
            self.adopt(ix);
            cx.notify();
            return;
        }
        let new_id = self.panes.len();
        self.panes.push(TermPane {
            tabs: vec![ix],
            active: ix,
        });
        let horizontal = matches!(edge, DockEdge::Left | DockEdge::Right);
        let new_first = matches!(edge, DockEdge::Left | DockEdge::Top);
        let split_id = self.next_split_id;
        self.next_split_id += 1;
        let state = cx.new(|_| ResizableState::default());
        let fresh = LayoutNode::Pane(new_id);
        let old = LayoutNode::Pane(target);
        let (first, second) = if new_first {
            (fresh, old)
        } else {
            (old, fresh)
        };
        let mut split = Some(LayoutNode::Split {
            id: split_id,
            horizontal,
            state,
            first: Box::new(first),
            second: Box::new(second),
        });
        replace_leaf(&mut self.layout, target, &mut split);
        self.focused_pane = new_id;
        self.show_hosts = false;
        self.emit_order(cx);
        self.emit_activated(ix, cx);
        cx.notify();
    }
}

fn walk_docs(node: &LayoutNode, panes: &[TermPane], out: &mut Vec<usize>) {
    match node {
        LayoutNode::Pane(id) => {
            if let Some(pane) = panes.get(*id) {
                out.extend(pane.tabs.iter().copied());
            }
        }
        LayoutNode::Split { first, second, .. } => {
            walk_docs(first, panes, out);
            walk_docs(second, panes, out);
        }
    }
}

#[derive(Clone)]
struct DraggedDoc {
    ix: usize,
    shell: usize,
}

#[derive(Clone, Copy)]
struct StripTab {
    doc: usize,
    shell: usize,
    sftp: bool,
}

struct DocGhost {
    label: SharedString,
}

impl Render for DocGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(26.))
            .px(px(8.))
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::border_focused())
            .bg(cx.theme().popover)
            .shadow_md()
            .text_size(px(12.5))
            .child(self.label.clone())
    }
}

impl Workspace {
    fn strip_tabs(&self, pane: usize, cx: &App) -> Vec<StripTab> {
        let docs = self
            .panes
            .get(pane)
            .map(|p| p.tabs.clone())
            .unwrap_or_default();
        let mut tabs = Vec::new();
        for doc in docs {
            if self.docs.get(doc).is_some_and(WorkDoc::is_sftp) {
                tabs.push(StripTab {
                    doc,
                    shell: 0,
                    sftp: true,
                });
                continue;
            }
            let shells = self.shell_indices(doc, cx);
            if shells.is_empty() {
                tabs.push(StripTab {
                    doc,
                    shell: 0,
                    sftp: false,
                });
                continue;
            }
            for shell in shells {
                tabs.push(StripTab {
                    doc,
                    shell,
                    sftp: false,
                });
            }
        }
        tabs
    }

    fn shell_count(&self, doc: usize, cx: &App) -> usize {
        match self.docs.get(doc).map(|doc| &doc.body) {
            Some(WorkBody::Local(local)) => local.read(cx).shell_count(),
            Some(WorkBody::Session { session, .. }) => session.read(cx).shell_count(),
            None => 0,
        }
    }

    /// Shell indices in the order this tab row paints them.
    fn shell_indices(&self, doc: usize, cx: &App) -> Vec<usize> {
        match self.docs.get(doc).map(|doc| &doc.body) {
            Some(WorkBody::Local(local)) => (0..local.read(cx).shell_count()).collect(),
            Some(WorkBody::Session { session, .. }) => session.read(cx).shell_strip_order(),
            None => Vec::new(),
        }
    }

    fn strip_tab_active(&self, pane: usize, tab: StripTab, cx: &App) -> bool {
        if self.shown(pane) != Some(tab.doc) {
            return false;
        }
        if tab.sftp {
            return true;
        }
        match self.docs.get(tab.doc).map(|doc| &doc.body) {
            Some(WorkBody::Local(local)) => local.read(cx).active_index() == tab.shell,
            Some(WorkBody::Session { session, .. }) => {
                let session = session.read(cx);
                session.shell_count() == 0
                    || session.focused_shell() == Some(tab.shell)
                    || (session.focused_shell().is_none() && tab.shell == 0)
            }
            None => false,
        }
    }

    fn render_strip(&self, pane: usize, cx: &mut Context<Self>) -> AnyElement {
        let tabs = self.strip_tabs(pane, cx);
        let tab_count = tabs.len();
        let mut strip = h_flex()
            .id(("work-strip", pane))
            .flex_1()
            .min_w_0()
            .px(px(8.))
            .gap(px(2.))
            .items_center()
            .overflow_x_scroll();
        for tab in tabs {
            let active = self.strip_tab_active(pane, tab, cx);
            strip = strip.child(self.render_tab(tab, pane, active, tab_count, cx));
        }
        if tab_count >= 2 || self.docs.len() >= 2 {
            strip = strip
                .on_drag_move(
                    cx.listener(|this, event: &DragMoveEvent<DraggedDoc>, _, cx| {
                        if !bounds_contain(event.bounds, event.event.position) {
                            return;
                        }
                        if this.hover.take().is_some() {
                            cx.notify();
                        }
                    }),
                )
                .on_drop(cx.listener(move |this, doc: &DraggedDoc, _, cx| {
                    this.move_into(doc.ix, pane, None, cx);
                }));
        }
        h_flex()
            .h(px(38.))
            .w_full()
            .items_center()
            .border_b_1()
            .border_color(theme::border())
            .child(strip)
            .child(self.render_pane_controls(pane, cx))
            .into_any_element()
    }

    fn activate_shell_tab(&mut self, tab: StripTab, cx: &mut Context<Self>) {
        self.activate_doc(tab.doc, cx);
        if tab.sftp {
            return;
        }
        match self.docs.get(tab.doc).map(|doc| match &doc.body {
            WorkBody::Local(local) => WorkBody::Local(local.clone()),
            WorkBody::Session {
                session,
                kind,
                surface,
            } => WorkBody::Session {
                session: session.clone(),
                kind: *kind,
                surface: surface.clone(),
            },
        }) {
            Some(WorkBody::Local(local)) => {
                local.update(cx, |local, cx| local.activate_shell(tab.shell, cx));
            }
            Some(WorkBody::Session { session, .. }) => {
                if session.read(cx).shell_count() > 0 {
                    session.update(cx, |session, cx| session.activate_terminal(tab.shell, cx));
                }
            }
            None => {}
        }
    }

    fn close_shell_tab(&mut self, tab: StripTab, cx: &mut Context<Self>) {
        if tab.sftp {
            self.close_doc(tab.doc, true, cx);
            return;
        }
        let count = self.shell_count(tab.doc, cx);
        if close_last_shell_closes_connection(count) {
            // The last numbered shell closes the connection, including its
            // SFTP tab.
            if let Some(session) = self
                .docs
                .get(tab.doc)
                .and_then(|doc| doc.session().cloned())
            {
                self.remove_session(&session, cx);
                cx.emit(WorkspaceEvent::SessionUnused(session));
            } else {
                self.close_doc(tab.doc, true, cx);
            }
            return;
        }
        match self.docs.get(tab.doc).map(|doc| match &doc.body {
            WorkBody::Local(local) => WorkBody::Local(local.clone()),
            WorkBody::Session {
                session,
                kind,
                surface,
            } => WorkBody::Session {
                session: session.clone(),
                kind: *kind,
                surface: surface.clone(),
            },
        }) {
            Some(WorkBody::Local(local)) => {
                local.update(cx, |local, cx| local.close_shell_at(tab.shell, cx));
            }
            Some(WorkBody::Session { session, .. }) => {
                session.update(cx, |session, cx| session.close_terminal(tab.shell, cx));
            }
            None => {}
        }
    }

    /// Close the SFTP tab in front. The connection stays while a shell tab
    /// remains; the last tab of that connection closes it.
    pub(crate) fn close_focused_sftp(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.shown(self.current_pane()) else {
            return;
        };
        if self.docs.get(ix).is_some_and(WorkDoc::is_sftp) {
            self.close_doc(ix, true, cx);
        }
    }

    /// Agent and inspector toggles, on the tab row of whatever is in front.
    /// The name already lives on the tab. Forwards and transfers sit in the
    /// panel icon's dropdown, so they cost the strip no width.
    fn render_pane_controls(&self, pane: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(ix) = self.shown(pane) else {
            return div().into_any_element();
        };
        let Some(doc) = self.docs.get(ix) else {
            return div().into_any_element();
        };
        match &doc.body {
            WorkBody::Local(local) => {
                let local = local.clone();
                let tools = local.update(cx, |local, cx| local.render_tools(cx));
                h_flex()
                    .flex_none()
                    .pr(px(8.))
                    .items_center()
                    .child(tools)
                    .into_any_element()
            }
            WorkBody::Session { session, .. } => {
                let session = session.clone();
                session.update(cx, |session, cx| {
                    h_flex()
                        .flex_none()
                        .gap(px(4.))
                        .pr(px(8.))
                        .items_center()
                        .when_some(session.render_agent_button(cx), |el, button| {
                            el.child(button)
                        })
                        .child(session.render_server_panel_toggle(cx))
                        .into_any_element()
                })
            }
        }
    }

    fn render_tab(
        &self,
        tab: StripTab,
        pane: usize,
        active: bool,
        tab_count: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let ix = tab.doc;
        let (icon, label, color, tip) = self.shell_tab_look(tab, cx);
        let ghost = SharedString::from(label.clone());
        let workspace = cx.entity().downgrade();
        let fg = cx.theme().foreground;
        let before = self.tab_slot == Some((tab.doc, tab.shell, false));
        let after = self.tab_slot == Some((tab.doc, tab.shell, true));
        h_flex()
            .id(("work-tab", tab.doc * 32 + tab.shell * 2 + tab.sftp as usize))
            .relative()
            .h(px(26.))
            .px(px(8.))
            .gap(px(6.))
            .items_center()
            .rounded(px(6.))
            .when(active && color.is_none(), |el| {
                el.bg(theme::element()).text_color(fg)
            })
            .when(active && color.is_some(), |el| el.text_color(fg))
            .when(!active, |el| {
                el.text_color(cx.theme().muted_foreground)
                    .hover(|s| s.bg(theme::field()))
            })
            .when_some(color, |el, color| {
                let paint = color.paint();
                el.bg(tint(paint, if active { 0.32 } else { 0.16 }))
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(paint))
            })
            .when(before, |el| el.child(tab_insert_mark(true)))
            .when(after, |el| el.child(tab_insert_mark(false)))
            .cursor_pointer()
            .when(color.is_none(), |el| {
                el.child(Icon::empty().path(icon).size(px(14.)))
            })
            .child(
                div()
                    .max_w(px(160.))
                    .truncate()
                    .text_size(px(12.5))
                    .child(label),
            )
            .when_some(tip, |el, tip| {
                el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .child(
                div()
                    .id((
                        "work-tab-close",
                        tab.doc * 32 + tab.shell * 2 + tab.sftp as usize,
                    ))
                    .px(px(2.))
                    .rounded(px(3.))
                    .text_color(theme::text_dim())
                    .hover(move |s| s.bg(theme::element_hover()).text_color(fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_shell_tab(tab, cx);
                        }),
                    )
                    .child("\u{00D7}"),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_shell_tab_menu(tab, event.position, cx);
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.activate_shell_tab(tab, cx)))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.is_middle_click() {
                    cx.stop_propagation();
                    this.close_shell_tab(tab, cx);
                }
            }))
            .when(tab_count >= 2, |el| {
                el.on_drag(
                    DraggedDoc {
                        ix,
                        shell: tab.shell,
                    },
                    move |doc, _, _, cx| {
                        let ix = doc.ix;
                        workspace
                            .update(cx, |this, cx| {
                                this.dragging = Some(ix);
                                this.hover = None;
                                this.tab_slot = None;
                                cx.notify();
                            })
                            .ok();
                        cx.new(|_| DocGhost {
                            label: ghost.clone(),
                        })
                    },
                )
                .on_drag_move(
                    cx.listener(move |this, event: &DragMoveEvent<DraggedDoc>, _, cx| {
                        this.track_tab_slot(tab, event.bounds, event.event.position, cx);
                    }),
                )
                .on_drop(cx.listener(move |this, doc: &DraggedDoc, _, cx| {
                    this.drop_shell_tab(doc, tab, pane, cx);
                }))
            })
            .into_any_element()
    }

    fn shell_tab_look(
        &self,
        tab: StripTab,
        cx: &App,
    ) -> (&'static str, String, Option<TabColor>, Option<String>) {
        // icon, label, color, tooltip
        match self.docs.get(tab.doc).map(|doc| &doc.body) {
            Some(WorkBody::Local(local)) => {
                let local = local.read(cx);
                (
                    "icons/laptop.svg",
                    local.shell_tab_label(tab.shell),
                    None,
                    None,
                )
            }
            Some(WorkBody::Session { session, kind, .. }) => {
                let session = session.read(cx);
                if tab.sftp || *kind == WorkKind::Sftp {
                    (
                        "icons/folder-open.svg",
                        sftp_tab_label(session.conn_info.display_name()),
                        None,
                        None,
                    )
                } else if session.shell_count() == 0 {
                    (
                        "icons/square-terminal.svg",
                        session.placeholder_tab_label(),
                        None,
                        None,
                    )
                } else {
                    (
                        "icons/square-terminal.svg",
                        session.shell_tab_label(tab.shell, cx),
                        session.shell_tab_color(tab.shell, cx),
                        session.shell_tab_tooltip(tab.shell, cx),
                    )
                }
            }
            None => ("icons/square-terminal.svg", String::new(), None, None),
        }
    }

    fn open_shell_tab_menu(
        &mut self,
        tab: StripTab,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.activate_shell_tab(tab, cx);
        if tab.sftp {
            return;
        }
        match self.docs.get(tab.doc).map(|doc| match &doc.body {
            WorkBody::Local(local) => WorkBody::Local(local.clone()),
            WorkBody::Session {
                session,
                kind,
                surface,
            } => WorkBody::Session {
                session: session.clone(),
                kind: *kind,
                surface: surface.clone(),
            },
        }) {
            Some(WorkBody::Local(local)) => {
                local.update(cx, |local, cx| {
                    local.request_tab_menu(tab.shell, position, cx)
                });
            }
            Some(WorkBody::Session { session, .. }) => {
                if session.read(cx).shell_count() > 0 {
                    session.update(cx, |session, cx| {
                        session.request_tab_menu(tab.shell, position, cx)
                    });
                }
            }
            None => {}
        }
    }

    fn drop_shell_tab(
        &mut self,
        dragged: &DraggedDoc,
        target: StripTab,
        pane: usize,
        cx: &mut Context<Self>,
    ) {
        let after = self
            .tab_slot
            .is_some_and(|(doc, shell, after)| doc == target.doc && shell == target.shell && after);
        let dragged_sftp = self.docs.get(dragged.ix).is_some_and(WorkDoc::is_sftp);
        if dragged.ix == target.doc && !target.sftp && !dragged_sftp {
            match self.docs.get(target.doc).map(|doc| match &doc.body {
                WorkBody::Local(local) => WorkBody::Local(local.clone()),
                WorkBody::Session {
                    session,
                    kind,
                    surface,
                } => WorkBody::Session {
                    session: session.clone(),
                    kind: *kind,
                    surface: surface.clone(),
                },
            }) {
                Some(WorkBody::Local(local)) => {
                    let shell = local.update(cx, |local, cx| {
                        local.reorder_shell(dragged.shell, target.shell, after, cx)
                    });
                    self.activate_shell_tab(
                        StripTab {
                            doc: target.doc,
                            shell,
                            sftp: false,
                        },
                        cx,
                    );
                    return;
                }
                Some(WorkBody::Session { session, .. }) => {
                    session.update(cx, |session, cx| {
                        session.reorder_shell_tab(dragged.shell, Some(target.shell), after, cx);
                    });
                    self.activate_shell_tab(
                        StripTab {
                            doc: target.doc,
                            shell: dragged.shell,
                            sftp: false,
                        },
                        cx,
                    );
                    return;
                }
                None => {}
            }
        }
        self.move_into(dragged.ix, pane, Some((target.doc, after)), cx);
    }

    fn track_tab_slot(
        &mut self,
        tab: StripTab,
        bounds: Bounds<Pixels>,
        point: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !bounds_contain(bounds, point) {
            if self
                .tab_slot
                .is_some_and(|(doc, shell, _)| doc == tab.doc && shell == tab.shell)
            {
                self.tab_slot = None;
                cx.notify();
            }
            return;
        }
        let after = point.x >= bounds.center().x;
        if self.tab_slot == Some((tab.doc, tab.shell, after)) {
            return;
        }
        self.tab_slot = Some((tab.doc, tab.shell, after));
        self.hover = None;
        cx.notify();
    }

    fn render_node(&self, node: &LayoutNode, cx: &mut Context<Self>) -> AnyElement {
        match node {
            LayoutNode::Pane(id) => self.render_cell(*id, cx),
            LayoutNode::Split {
                id,
                horizontal,
                state,
                first,
                second,
            } => {
                let leading = self.render_node(first, cx);
                let trailing = self.render_node(second, cx);
                let panel = |child: AnyElement| {
                    resizable_panel()
                        .size(px(360.))
                        .size_range(px(160.)..Pixels::MAX)
                        .child(child)
                };
                let name = SharedString::from(format!("work-split-{id}"));
                if *horizontal {
                    h_resizable(name)
                        .with_state(state)
                        .child(panel(leading))
                        .child(panel(trailing))
                        .into_any_element()
                } else {
                    v_resizable(name)
                        .with_state(state)
                        .child(panel(leading))
                        .child(panel(trailing))
                        .into_any_element()
                }
            }
        }
    }

    fn render_cell(&self, pane: usize, cx: &mut Context<Self>) -> AnyElement {
        let doc = self
            .shown(pane)
            .and_then(|ix| self.docs.get(ix))
            .map(|doc| match &doc.body {
                WorkBody::Session { surface, .. } => surface.clone().into_any_element(),
                WorkBody::Local(local) => local.clone().into_any_element(),
            });
        v_flex()
            .size_full()
            .overflow_hidden()
            .child(self.render_strip(pane, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .children(doc)
                    .when(self.dragging.is_some(), |el| {
                        el.child(self.render_overlay(pane, cx))
                    }),
            )
            .into_any_element()
    }

    fn render_overlay(&self, pane: usize, cx: &mut Context<Self>) -> AnyElement {
        let hover = self
            .hover
            .and_then(|(id, edge)| (id == pane).then_some(edge));
        let from_other = self
            .dragging
            .is_some_and(|ix| self.pane_for(ix) != Some(pane));
        let center_hot = self.hover.is_none() && from_other;
        let band = |edge: DockEdge| {
            let hot = hover == Some(edge);
            let label = match edge {
                DockEdge::Left => "Dock left",
                DockEdge::Right => "Dock right",
                DockEdge::Top => "Dock above",
                DockEdge::Bottom => "Dock below",
            };
            div()
                .absolute()
                .map(|el| match edge {
                    DockEdge::Left => el.top(px(8.)).left(px(8.)).bottom(px(8.)).w(relative(0.2)),
                    DockEdge::Right => el.top(px(8.)).right(px(8.)).bottom(px(8.)).w(relative(0.2)),
                    DockEdge::Top => el
                        .top(px(8.))
                        .left(relative(0.22))
                        .right(relative(0.22))
                        .h(relative(0.2)),
                    DockEdge::Bottom => el
                        .bottom(px(8.))
                        .left(relative(0.22))
                        .right(relative(0.22))
                        .h(relative(0.2)),
                })
                .rounded(px(8.))
                .border_1()
                .border_color(if hot {
                    theme::accent()
                } else {
                    tint(theme::accent(), 0.45)
                })
                .bg(tint(theme::accent(), if hot { 0.34 } else { 0.14 }))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .font_semibold()
                .text_color(if hot {
                    cx.theme().foreground
                } else {
                    theme::text_dim()
                })
                .child(label)
        };
        div()
            .id(("work-dock", pane))
            .absolute()
            .inset_0()
            .occlude()
            .child(band(DockEdge::Left))
            .child(band(DockEdge::Right))
            .child(band(DockEdge::Top))
            .child(band(DockEdge::Bottom))
            .when(center_hot, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(relative(0.28))
                        .left(relative(0.28))
                        .right(relative(0.28))
                        .bottom(relative(0.28))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme::accent())
                        .bg(tint(theme::accent(), 0.28))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .font_semibold()
                        .child("Move here"),
                )
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedDoc>, _, cx| {
                    if !bounds_contain(event.bounds, event.event.position) {
                        return;
                    }
                    let edge = dock_edge_at(event.bounds, event.event.position);
                    let next = edge.map(|edge| (pane, edge));
                    if this.hover != next {
                        this.hover = next;
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(move |this, doc: &DraggedDoc, _, cx| {
                if let Some((id, edge)) = this.hover {
                    if id == pane {
                        this.dock_on_edge(doc.ix, pane, edge, cx);
                        return;
                    }
                }
                this.move_into(doc.ix, pane, None, cx);
            }))
            .into_any_element()
    }
}

fn tint(color: Hsla, alpha: f32) -> Hsla {
    Hsla { a: alpha, ..color }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.dragging.is_some() && !cx.has_active_drag() {
            self.dragging = None;
            self.hover = None;
            self.tab_slot = None;
        }
        let layout = self.layout.clone();
        self.render_node(&layout, cx)
    }
}
