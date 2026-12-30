use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use crate::ui::scale::px;
use gpui::prelude::*;
use gpui::{
    div, Anchor, AnyElement, App, Axis, Bounds, Context, CursorStyle, DragMoveEvent, Entity,
    EventEmitter, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString,
    Subscription, Task, Window,
};

use gpui_component::{
    h_flex, resizable::HandleEdge, resize_handle, tooltip::Tooltip, v_flex, ActiveTheme as _, Icon,
    IconName,
};
use uuid::Uuid;

use crate::preferences::Preferences;
use crate::theme;
use crate::ui::app::ToggleSettings;
use crate::ui::hints;
use crate::ui::hosts::sharing;
use crate::ui::menu::{ContextMenu, ContextMenuItem};
use crate::ui::sync::SyncService;
use crate::ui::VaultState;
use gssh::vault::{ConnectionKind, ExportScope, ProxyChoice, ServerEntrySummary};

/// Designed width before the user drags the right edge.
pub(crate) const SIDEBAR_WIDTH: f32 = 232.;
/// Narrow enough that All hosts and Local still read.
const SIDEBAR_MIN_WIDTH: f32 = 176.;
/// Wide enough for a long host name, short of covering the session.
const SIDEBAR_MAX_WIDTH: f32 = 480.;
/// Designed pixels kept for the session beside the sidebar.
const SIDEBAR_RESERVED: f32 = 420.;
const ROW_HEIGHT: f32 = 28.;
const SIDEBAR_GROUP: &str = "sidebar-host-row";
/// Cap on how many closed-but-recent hosts the RECENT zone shows. The full
/// catalog lives behind the "All hosts" button, so this stays a short list.
const RECENT_LIMIT: usize = 6;
/// Long enough that moving across the list does not open a card.
const HOST_DETAIL_DELAY: Duration = Duration::from_millis(500);
/// Drag auto-scroll cadence while the pointer stays near the list edge.
const HOST_DRAG_AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(50);

/// Live connection state of a host that has an open session. Hosts without an
/// open session are absent from the list and rendered as [`HostStatus::Offline`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HostStatus {
    /// No open session.
    Offline,
    /// Session opened, SSH handshake in progress.
    Connecting,
    /// Live SSH connection.
    Connected,
    /// Session open but the connection dropped.
    Disconnected,
}

/// Where a dragged host would land. `after` is the lower half of the row.
struct HostDropSlot {
    id: Uuid,
    after: bool,
}

#[derive(Clone, Copy)]
enum HostDropPosition {
    Row { target: Uuid, after: bool },
    End,
}

/// The host being dragged. Rows and folder headers resolve where it lands.
#[derive(Clone)]
struct DraggedHost {
    id: Uuid,
}

pub enum SidebarEvent {
    OpenServer(Uuid),
    OpenSftp(Uuid),
    /// A numbered shell on this host. A host that is already open gets the
    /// next shell on the same connection.
    OpenTerminal(Uuid),
    CloseServer(Uuid),
    AddServerRequested,
    ShowAllServers,
    EditServerRequested(Uuid),
    DuplicateServerRequested(Uuid),
    DeleteServerRequested(Uuid),
    /// Seal one connection, or every connection in a folder, into a file.
    ExportRequested(ExportScope),
    SettingsRequested,
    /// Open a terminal on this computer.
    OpenLocal,
}

pub struct Sidebar {
    vault_state: Entity<VaultState>,
    active_server_id: Option<String>,
    /// Open sessions in tab order. A `Vec`, not a map, so rows don't jump as
    /// sessions come and go.
    sessions: Vec<(String, HostStatus)>,
    /// Right-click on a host opens its actions at the cursor.
    host_menu: Option<(Uuid, Point<Pixels>)>,
    /// Right-click on a folder opens its actions at the cursor.
    group_menu: Option<(Uuid, Point<Pixels>)>,
    /// Folder paths the user folded shut. A path absent here is open, so a
    /// new folder shows its hosts without a saved preference.
    collapsed_groups: HashSet<String>,
    /// The host being dragged, so its row can dim until the gesture ends.
    dragging_host: Option<Uuid>,
    /// The local terminal row is the one in front. Mutually exclusive with
    /// [`Self::active_server_id`].
    local_selected: bool,
    /// The row under the pointer, and whether the host would land after it.
    drop_slot: Option<HostDropSlot>,
    /// The folder header under the pointer. A drop there appends to that folder.
    drop_group: Option<String>,
    /// Scroll state of the grouped host list, used for drag auto-scroll.
    list_scroll: ScrollHandle,
    /// Last pointer position and viewport seen during a host drag.
    drag_pointer: Option<Point<Pixels>>,
    drag_scroll_bounds: Option<Bounds<Pixels>>,
    /// Keeps edge scrolling alive while the pointer is not moving.
    drag_autoscroll_task: Option<Task<()>>,
    /// Keeps the Escape hook alive for as long as this sidebar exists.
    _drag_escape_subscription: Subscription,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(
        vault_state: Entity<VaultState>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&vault_state, |_, _, cx| cx.notify()).detach();
        let sidebar = cx.entity().downgrade();
        let drag_escape_subscription = cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key != "escape" || !cx.has_active_drag() {
                return;
            }
            let host_drag = sidebar
                .update(cx, |this, cx| {
                    let host_drag = this.dragging_host.is_some();
                    if host_drag {
                        this.dragging_host = None;
                        this.drop_slot = None;
                        this.drop_group = None;
                        this.drag_pointer = None;
                        this.drag_scroll_bounds = None;
                        this.drag_autoscroll_task = None;
                        cx.notify();
                    }
                    host_drag
                })
                .unwrap_or(false);
            if host_drag {
                cx.stop_active_drag(window);
                cx.stop_propagation();
            }
        });
        Self {
            vault_state,
            active_server_id: None,
            sessions: Vec::new(),
            host_menu: None,
            group_menu: None,
            collapsed_groups: HashSet::new(),
            dragging_host: None,
            drop_slot: None,
            drop_group: None,
            list_scroll: ScrollHandle::new(),
            drag_pointer: None,
            drag_scroll_bounds: None,
            drag_autoscroll_task: None,
            _drag_escape_subscription: drag_escape_subscription,
            local_selected: false,
        }
    }

    pub fn set_active_server(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.active_server_id = id;
        self.local_selected = false;
        cx.notify();
    }

    /// The local terminal is in front. Clears the host highlight.
    pub fn show_local(&mut self, cx: &mut Context<Self>) {
        self.local_selected = true;
        self.active_server_id = None;
        cx.notify();
    }

    /// Width for this frame: the saved drag, or the built-in width, clamped
    /// so the session beside the sidebar keeps room.
    pub(crate) fn laid_out_width(window: &Window, cx: &App) -> f32 {
        let saved = Preferences::sidebar_width(cx).unwrap_or(SIDEBAR_WIDTH);
        clamp_sidebar_width(saved, window.viewport_size().width.as_f32())
    }

    /// Apply a drag. Returns whether the width changed, so the window frame
    /// can resize around it.
    pub(crate) fn resize_to(width: f32, window: &Window, cx: &mut App) -> bool {
        let width = clamp_sidebar_width(width, window.viewport_size().width.as_f32());
        if Self::laid_out_width(window, cx) == width {
            return false;
        }
        Preferences::set_sidebar_width(width, cx);
        true
    }

    /// Replace the ordered list of open sessions. The caller (app_view) owns
    /// tab order, so the OPEN zone mirrors it exactly.
    pub fn set_sessions(&mut self, sessions: Vec<(String, HostStatus)>, cx: &mut Context<Self>) {
        if self.sessions != sessions {
            self.sessions = sessions;
            cx.notify();
        }
    }

    /// One host row. `compact` rows (recent hosts) are dimmed. `show_close`
    /// adds a disconnect button, for open sessions only. `reorder_group` is
    /// the folder the row starts in; the drag may end in another folder.
    /// `None` for rows whose order is the tab list or recency. `Some("")` is
    /// the folder of hosts that have no folder of their own.
    #[allow(clippy::too_many_arguments)]
    fn host_row(
        &self,
        ui_idx: usize,
        entry: &ServerEntrySummary,
        subtitle: SharedString,
        status: HostStatus,
        compact: bool,
        show_close: bool,
        shortcut: Option<SharedString>,
        reorder_group: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // While the shortcut hints show, the tab number takes the place of the
        // subtitle and the row controls.
        let hint = shortcut.filter(|_| hints::is_shown(cx));
        let theme = cx.theme();
        let bg_element_hover = theme.list_hover;
        let bg_element_active = theme.list_active;
        let text = theme.foreground;
        let text_muted = theme.muted_foreground;
        let text_dim = theme::text_dim();
        let row_hover = theme::field();
        let row_selected = theme::accent_soft();
        let status_online = theme::status_online();
        let status_connecting = theme.warning;
        let status_down = theme.danger;

        let entry_id = entry.id;
        // An imported host can have an empty label; its address stands in.
        let label: SharedString = if entry.label.is_empty() {
            entry.host.clone()
        } else {
            entry.label.clone()
        }
        .into();
        let team_name = entry.team_name.clone();
        let entry_id_str = entry_id.to_string();
        let is_active = self.active_server_id.as_deref() == Some(entry_id_str.as_str());
        let group_id: SharedString = format!("{SIDEBAR_GROUP}-{ui_idx}").into();

        let label_color = if compact { text_muted } else { text };

        let dot_color = match status {
            HostStatus::Connected => status_online,
            HostStatus::Connecting => status_connecting,
            HostStatus::Disconnected => status_down,
            HostStatus::Offline => theme::status_off(),
        };
        let dot = div().size(px(6.)).flex_none().rounded_full().bg(dot_color);

        let row = h_flex()
            .id(("sidebar-host", ui_idx))
            .group(group_id.clone())
            .relative()
            .flex_none()
            .h(px(ROW_HEIGHT))
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(6.))
            .items_center()
            .cursor_pointer()
            .when(is_active, |el| el.bg(row_selected))
            .when(!is_active, |el| {
                el.hover(|s| s.bg(row_hover))
                    .active(|s| s.bg(bg_element_active))
            })
            .child(dot)
            // The name, and right after it the mark of a host shared with a
            // team. The mark stays with the name: further right it would hang
            // in the space the subtitle leaves empty while the row is hovered.
            // The row is too narrow for the team's name, so that is a tooltip.
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .items_center()
                    .child(
                        div()
                            .min_w_0()
                            .text_color(label_color)
                            .text_size(px(13.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .truncate()
                            .child(label.clone()),
                    )
                    .children(team_name.map(|team| {
                        div()
                            .id(("sidebar-host-team", ui_idx))
                            .flex_none()
                            .text_color(text_dim)
                            .tooltip(move |window, cx| {
                                Tooltip::new(format!("Shared with {team}")).build(window, cx)
                            })
                            .child(Icon::new(IconName::User).size(px(10.)))
                    })),
            )
            // Trailing slot: the subtitle, unless a shortcut hint or the
            // close button needs that space. The close button sits on top so
            // the two never fight for width.
            .child(
                div()
                    .flex_none()
                    .when(show_close, |el| {
                        el.group_hover(group_id.clone(), |s| s.invisible())
                    })
                    .when((show_close && is_active) || hint.is_some(), |el| {
                        el.invisible()
                    })
                    .child(subtitle_badge(
                        ("sidebar-host-kind", ui_idx),
                        status,
                        entry.kind,
                        subtitle,
                    )),
            )
            .when(hint.is_some() || show_close, |row| {
                row.child(
                    h_flex()
                        .absolute()
                        .right(px(4.))
                        .flex_none()
                        .gap(px(1.))
                        .items_center()
                        .when_some(hint.clone(), |row, keys| row.child(hints::badge(keys)))
                        .when(show_close && hint.is_none(), |row| {
                            row.child(
                                div()
                                    .id(("sidebar-host-close", ui_idx))
                                    .size(px(16.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(3.))
                                    .text_color(text_dim)
                                    .invisible()
                                    .when(is_active, |el| el.visible())
                                    .group_hover(group_id.clone(), |s| s.visible())
                                    .hover(|s| s.bg(bg_element_hover).text_color(text))
                                    .active(|s| {
                                        s.bg(bg_element_active).text_color(theme::red_error())
                                    })
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Close session").build(window, cx)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |_, _: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(SidebarEvent::CloseServer(entry_id));
                                        }),
                                    )
                                    .child(Icon::new(IconName::Close).size(px(10.))),
                            )
                        }),
                )
            })
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(SidebarEvent::OpenServer(entry_id));
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.group_menu = None;
                    this.host_menu = Some((entry_id, event.position));
                    cx.notify();
                }),
            );
        let route = proxy_route(
            entry.proxy,
            self.vault_state
                .read(cx)
                .manager()
                .map(|vault| vault.list_proxies())
                .unwrap_or_default(),
        );
        let detail = host_detail(entry, status, route, unix_now());
        let row = row
            .tooltip(move |window, cx| {
                let detail = detail.clone();
                Tooltip::element(move |_, cx| host_detail_card(&detail, cx)).build(window, cx)
            })
            .tooltip_show_delay(HOST_DETAIL_DELAY);
        match reorder_group {
            Some(group_key) => {
                self.with_host_reorder(row, entry_id, group_key, label, status, entry.kind, cx)
            }
            None => row,
        }
        .into_any_element()
    }
}

/// The name a host row shows: the label, or the address when the label is empty.
fn host_display_name(entry: &ServerEntrySummary) -> &str {
    if entry.label.is_empty() {
        &entry.host
    } else {
        &entry.label
    }
}

/// The same separator [`gssh::vault`] uses when it joins a folder path, so
/// "Work / EU" is the group EU inside the group Work.
const GROUP_PATH_SEP: &str = " / ";

/// One group in the sidebar tree. `path` is the full "parent / child" key.
/// Hosts on this node sit in this group itself; hosts in a child group sit
/// on that child.
struct GroupNode<'a> {
    name: String,
    path: String,
    hosts: Vec<&'a ServerEntrySummary>,
    children: Vec<GroupNode<'a>>,
}

/// Hosts nested by each segment of their group path. A host with no group
/// lands in the ungrouped list, which the sidebar paints after the tree.
fn group_tree<'a>(
    entries: impl IntoIterator<Item = &'a ServerEntrySummary>,
) -> (Vec<GroupNode<'a>>, Vec<&'a ServerEntrySummary>) {
    let mut roots = Vec::new();
    let mut ungrouped = Vec::new();
    for entry in entries {
        let Some(path) = entry.group_name.as_deref().filter(|name| !name.is_empty()) else {
            ungrouped.push(entry);
            continue;
        };
        let segments: Vec<&str> = path
            .split(GROUP_PATH_SEP)
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.is_empty() {
            ungrouped.push(entry);
            continue;
        }
        insert_host(&mut roots, "", &segments, entry);
    }
    sort_nodes(&mut roots);
    ungrouped.sort_by_key(|entry| host_order_key(entry));
    (roots, ungrouped)
}

fn insert_host<'a>(
    nodes: &mut Vec<GroupNode<'a>>,
    parent_path: &str,
    segments: &[&str],
    entry: &'a ServerEntrySummary,
) {
    let Some((name, rest)) = segments.split_first() else {
        return;
    };
    let path = if parent_path.is_empty() {
        (*name).to_string()
    } else {
        format!("{parent_path}{GROUP_PATH_SEP}{name}")
    };
    if !nodes.iter().any(|node| node.name == *name) {
        nodes.push(GroupNode {
            name: (*name).to_string(),
            path: path.clone(),
            hosts: Vec::new(),
            children: Vec::new(),
        });
    }
    let Some(node) = nodes.iter_mut().find(|node| node.name == *name) else {
        return;
    };
    if rest.is_empty() {
        node.hosts.push(entry);
    } else {
        insert_host(&mut node.children, &path, rest, entry);
    }
}

fn sort_nodes(nodes: &mut [GroupNode<'_>]) {
    nodes.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    for node in nodes {
        node.hosts.sort_by_key(|entry| host_order_key(entry));
        sort_nodes(&mut node.children);
    }
}

/// Hosts in this group and in every group under it.
/// Ids and saved places for one folder, in the order the sidebar shows them.
/// `group_key` is empty for hosts that have no folder.
fn group_orders(entries: &[ServerEntrySummary], group_key: &str) -> Vec<(Uuid, i64)> {
    let (roots, ungrouped) = group_tree(entries.iter());
    let hosts = if group_key.is_empty() {
        ungrouped
    } else {
        hosts_on_path(&roots, group_key)
    };
    hosts
        .into_iter()
        .map(|entry| (entry.id, entry.sort_order))
        .collect()
}

fn hosts_on_path<'a>(nodes: &[GroupNode<'a>], path: &str) -> Vec<&'a ServerEntrySummary> {
    for node in nodes {
        if node.path == path {
            return node.hosts.clone();
        }
        if node.children.iter().any(|child| path_contains(child, path)) {
            return hosts_on_path(&node.children, path);
        }
    }
    Vec::new()
}

fn path_contains(node: &GroupNode<'_>, path: &str) -> bool {
    node.path == path || node.children.iter().any(|child| path_contains(child, path))
}

/// Host rows in the same data order the grouped sidebar paints them, with
/// the folder each row belongs to. The ungrouped folder key is empty.
fn flattened_host_order(entries: &[ServerEntrySummary]) -> Vec<(Uuid, String)> {
    fn push_nodes(nodes: &[GroupNode<'_>], out: &mut Vec<(Uuid, String)>) {
        for node in nodes {
            push_nodes(&node.children, out);
            out.extend(node.hosts.iter().map(|entry| (entry.id, node.path.clone())));
        }
    }

    let (roots, ungrouped) = group_tree(entries.iter());
    let mut out = Vec::new();
    push_nodes(&roots, &mut out);
    out.extend(ungrouped.iter().map(|entry| (entry.id, String::new())));
    out
}

/// The row a context-menu Move command targets. Moving up lands before the
/// previous row; moving down lands after the next row, including across a
/// folder boundary.
fn move_target_in_sidebar_order(
    order: &[(Uuid, String)],
    dragged: Uuid,
    down: bool,
) -> Option<(Uuid, String, bool)> {
    let index = order.iter().position(|(id, _)| *id == dragged)?;
    let target_index = if down {
        index.checked_add(1)?
    } else {
        index.checked_sub(1)?
    };
    let (target, group) = order.get(target_index)?;
    Some((*target, group.clone(), down))
}

fn host_count(node: &GroupNode<'_>) -> usize {
    node.hosts.len() + node.children.iter().map(host_count).sum::<usize>()
}

/// Placed hosts first, in the order the user dragged them. A host that has
/// never been placed (`0`) follows them, by name.
pub(crate) fn host_order_key(entry: &ServerEntrySummary) -> (u8, i64, String, Uuid) {
    let name = host_display_name(entry).to_lowercase();
    if entry.sort_order > 0 {
        (0, entry.sort_order, name, entry.id)
    } else {
        (1, 0, name, entry.id)
    }
}

/// Gap between two saved places, so a later drag can land between them
/// without rewriting the rest of the folder.
const ORDER_GAP: i64 = 1024;

/// Move `dragged` to the `target` row. `after` lands it on the lower half.
/// The dragged host may be absent, which is the cross-folder insert case.
/// `None` when that is already where it sits.
fn place_host(ids: &[Uuid], dragged: Uuid, target: Uuid, after: bool) -> Option<Vec<Uuid>> {
    if dragged == target {
        return None;
    }
    let mut next = ids.to_vec();
    if let Some(from) = next.iter().position(|id| *id == dragged) {
        next.remove(from);
    }
    let mut index = next.iter().position(|id| *id == target)?;
    if after {
        index += 1;
    }
    next.insert(index, dragged);
    (next != ids).then_some(next)
}

/// Move `dragged` to the end of a folder, or insert it there when it came
/// from another folder. `None` when it is already last.
fn place_host_at_end(ids: &[Uuid], dragged: Uuid) -> Option<Vec<Uuid>> {
    let mut next = ids.to_vec();
    if let Some(from) = next.iter().position(|id| *id == dragged) {
        next.remove(from);
    }
    next.push(dragged);
    (next != ids).then_some(next)
}

/// Ranks to write after a drag. One host when a single rank puts it between
/// its new neighbors. The whole folder when a host that was never placed has
/// to sit where a single rank cannot describe, because an unset host always
/// sorts after every placed one.
fn orders_after_move(
    current: &[(Uuid, i64)],
    dragged: Uuid,
    target: Uuid,
    after: bool,
) -> Option<Vec<(Uuid, i64)>> {
    let ids: Vec<Uuid> = current.iter().map(|(id, _)| *id).collect();
    let next = place_host(&ids, dragged, target, after)?;
    orders_for_arrangement(current, next, dragged)
}

fn orders_after_append(current: &[(Uuid, i64)], dragged: Uuid) -> Option<Vec<(Uuid, i64)>> {
    let ids: Vec<Uuid> = current.iter().map(|(id, _)| *id).collect();
    let next = place_host_at_end(&ids, dragged)?;
    orders_for_arrangement(current, next, dragged)
}

fn orders_for_arrangement(
    current: &[(Uuid, i64)],
    next: Vec<Uuid>,
    dragged: Uuid,
) -> Option<Vec<(Uuid, i64)>> {
    let order_of = |id: Uuid| -> i64 {
        current
            .iter()
            .find(|(candidate, _)| *candidate == id)
            .map(|(_, order)| *order)
            .unwrap_or(0)
    };
    let index = next.iter().position(|id| *id == dragged)?;
    let placed = |id: Uuid| order_of(id) > 0;
    let before_placed = next[..index].iter().copied().all(placed);
    let rest = &next[index + 1..];
    let placed_run = rest.iter().copied().take_while(|id| placed(*id)).count();
    // Unset hosts form a tail. A rank can land in front of that tail. It
    // cannot land inside it: an unset host would still sort after the rank.
    let tail_is_unset = rest[placed_run..].iter().copied().all(|id| !placed(id));
    if before_placed && tail_is_unset {
        let left = next[..index].last().copied().map(order_of);
        let right = (placed_run > 0).then(|| order_of(rest[0]));
        if let Some(rank) = rank_between(left, right) {
            if rank != order_of(dragged) {
                return Some(vec![(dragged, rank)]);
            }
        }
    }
    Some(spaced(&next))
}

fn rank_between(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    let rank = match (left, right) {
        (Some(left), Some(right)) if right > left + 1 => left + (right - left) / 2,
        (Some(left), None) => left.checked_add(ORDER_GAP)?,
        (None, Some(right)) => right / 2,
        _ => return None,
    };
    (rank > 0).then_some(rank)
}

fn spaced(ids: &[Uuid]) -> Vec<(Uuid, i64)> {
    ids.iter()
        .enumerate()
        .map(|(index, id)| (*id, (index as i64 + 1) * ORDER_GAP))
        .collect()
}

fn pointer_over(bounds: Bounds<Pixels>, point: Point<Pixels>) -> bool {
    let x = point.x - bounds.origin.x;
    let y = point.y - bounds.origin.y;
    x >= px(0.) && y >= px(0.) && x <= bounds.size.width && y <= bounds.size.height
}

/// The drag of the sidebar's right edge. The window frame hears it
/// anywhere; the handle only starts it.
pub(crate) struct SidebarResize {
    /// Set when the drag starts. `None` until then, so the first move can
    /// still lock the origin if the start hook has not run.
    start_x: Rc<Cell<Option<f32>>>,
    start_width: f32,
}

impl SidebarResize {
    /// Width with the pointer at `x`. Dragging right grows the sidebar.
    ///
    /// `x` is a window pixel. The saved width is a designed pixel, the size
    /// at zoom 1, so the drag is divided by the current zoom.
    pub(crate) fn width_at(&self, x: f32) -> f32 {
        let start_x = match self.start_x.get() {
            Some(start) => start,
            None => {
                self.start_x.set(Some(x));
                x
            }
        };
        let delta = (x - start_x) / crate::ui::scale::factor();
        self.start_width + delta
    }
}

struct SidebarResizeGhost;

impl Render for SidebarResizeGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size(px(0.))
    }
}

/// The band on the sidebar's right edge. It hugs that edge so the parent
/// clip does not eat the grab.
pub(crate) fn sidebar_resize_handle(start_width: f32) -> impl IntoElement {
    let drag = SidebarResize {
        start_x: Rc::new(Cell::new(None)),
        start_width,
    };
    // The stock handle paints a full-height hairline. This edge has no
    // divider; the mark only shows while the pointer is dragging it.
    resize_handle("sidebar-resize", Axis::Horizontal)
        .inside(HandleEdge::Trailing)
        .with_appearance(Rc::new(|handle, _, _| {
            if !handle.is_active() {
                return Some(div().into_any_element());
            }
            Some(
                div()
                    .flex_none()
                    .h_full()
                    .w(px(1.))
                    .bg(theme::accent())
                    .into_any_element(),
            )
        }))
        .on_drag(drag, |drag, _, window, cx| {
            drag.start_x.set(Some(window.mouse_position().x.as_f32()));
            cx.stop_propagation();
            cx.new(|_| SidebarResizeGhost)
        })
}

fn clamp_sidebar_width(width: f32, window_width: f32) -> f32 {
    // `window_width` is window pixels. The limits and `width` are designed
    // pixels, so the window is measured in the same unit as the sidebar.
    let window_width = window_width / crate::ui::scale::factor();
    let max = (window_width - SIDEBAR_RESERVED).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    if !width.is_finite() {
        return SIDEBAR_WIDTH;
    }
    width.round().clamp(SIDEBAR_MIN_WIDTH, max)
}

fn order_mark(at_top: bool) -> gpui::Div {
    let mark = div()
        .absolute()
        .left(px(8.))
        .right(px(8.))
        .h(px(2.))
        .rounded_full()
        .bg(theme::accent());
    if at_top {
        mark.top(px(0.))
    } else {
        mark.bottom(px(0.))
    }
}

struct HostDragGhost {
    label: SharedString,
    status: HostStatus,
    kind: ConnectionKind,
}

impl Render for HostDragGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dot_color = match self.status {
            HostStatus::Connected => theme::status_online(),
            HostStatus::Connecting => cx.theme().warning,
            HostStatus::Disconnected => cx.theme().danger,
            HostStatus::Offline => theme::status_off(),
        };
        h_flex()
            .h(px(ROW_HEIGHT))
            .px(px(8.))
            .gap(px(8.))
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::border_focused())
            .bg(cx.theme().popover)
            .shadow_md()
            .text_size(px(13.))
            .text_color(cx.theme().foreground)
            .child(div().size(px(6.)).flex_none().rounded_full().bg(dot_color))
            .child(
                div()
                    .max_w(px(180.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .truncate()
                    .child(self.label.clone()),
            )
            .child(crate::ui::hosts::icon::connection_mark(
                self.kind,
                13.,
                theme::text_dim(),
            ))
    }
}

impl Sidebar {
    fn with_host_reorder(
        &self,
        row: gpui::Stateful<gpui::Div>,
        entry_id: Uuid,
        group_key: &str,
        label: SharedString,
        status: HostStatus,
        kind: ConnectionKind,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let show_before = self
            .drop_slot
            .as_ref()
            .is_some_and(|slot| slot.id == entry_id && !slot.after);
        let show_after = self
            .drop_slot
            .as_ref()
            .is_some_and(|slot| slot.id == entry_id && slot.after);
        let dragging = self.dragging_host == Some(entry_id);
        let sidebar = cx.entity().downgrade();
        let drop_group = group_key.to_string();

        row.when(dragging, |row| row.opacity(0.4))
            .when(show_before, |row| row.child(order_mark(true)))
            .when(show_after, |row| row.child(order_mark(false)))
            .on_drag(DraggedHost { id: entry_id }, move |_, _, _, cx| {
                sidebar
                    .update(cx, |this, cx| {
                        this.dragging_host = Some(entry_id);
                        this.drop_slot = None;
                        this.drop_group = None;
                        this.drag_pointer = None;
                        this.drag_scroll_bounds = None;
                        this.host_menu = None;
                        this.start_drag_autoscroll(cx);
                        cx.notify();
                    })
                    .ok();
                cx.new(|_| HostDragGhost {
                    label: label.clone(),
                    status,
                    kind,
                })
            })
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<DraggedHost>, window, cx| {
                    let inside = pointer_over(event.bounds, event.event.position);
                    if inside {
                        cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
                    }
                    if !inside {
                        if this
                            .drop_slot
                            .as_ref()
                            .is_some_and(|slot| slot.id == entry_id)
                        {
                            this.drop_slot = None;
                            cx.notify();
                        }
                        return;
                    }
                    let after = event.event.position.y >= event.bounds.center().y;
                    if this
                        .drop_slot
                        .as_ref()
                        .is_some_and(|slot| slot.id == entry_id && slot.after == after)
                    {
                        return;
                    }
                    this.drop_slot = Some(HostDropSlot {
                        id: entry_id,
                        after,
                    });
                    this.drop_group = None;
                    cx.notify();
                },
            ))
            .on_drop(cx.listener(move |this, dragged: &DraggedHost, _, cx| {
                let after = this
                    .drop_slot
                    .as_ref()
                    .is_some_and(|slot| slot.id == entry_id && slot.after);
                this.move_host(
                    dragged.id,
                    &drop_group,
                    HostDropPosition::Row {
                        target: entry_id,
                        after,
                    },
                    cx,
                );
            }))
    }

    fn move_host(
        &mut self,
        dragged: Uuid,
        group_key: &str,
        position: HostDropPosition,
        cx: &mut Context<Self>,
    ) {
        self.dragging_host = None;
        self.drop_slot = None;
        self.drop_group = None;
        self.drag_pointer = None;
        self.drag_scroll_bounds = None;
        self.drag_autoscroll_task = None;
        let entries = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.list_entries().ok())
            .unwrap_or_default();
        let current = group_orders(&entries, group_key);
        let updates = match position {
            HostDropPosition::Row { target, after } => {
                orders_after_move(&current, dragged, target, after)
            }
            HostDropPosition::End => orders_after_append(&current, dragged),
        };
        let Some(updates) = updates else {
            cx.notify();
            return;
        };
        let target_group = if group_key.is_empty() {
            None
        } else {
            let Some(group) = self.group_id(group_key, cx) else {
                tracing::error!(
                    group = group_key,
                    "failed to find host group for drag target"
                );
                cx.notify();
                return;
            };
            Some(group)
        };
        let saved = self.vault_state.update(cx, |state, cx| {
            let Some(vault) = state.manager_mut() else {
                return false;
            };
            match vault.move_host_to_group(dragged, target_group, &updates) {
                Ok(changed) => {
                    if changed {
                        cx.notify();
                    }
                    changed
                }
                Err(error) => {
                    tracing::error!(?error, "failed to save moved host");
                    false
                }
            }
        });
        cx.notify();
        if saved {
            SyncService::global(cx).update(cx, |service, cx| service.sync_now(cx));
        }
    }
}

/// A group row. Click folds everything under it shut, or opens it again.
/// `label` is this group's own name; `key` is the full path, so two groups
/// with the same name under different parents stay apart.
fn folder_header(
    collapsed: &HashSet<String>,
    label: &str,
    key: &str,
    drop_key: &str,
    depth: usize,
    count: usize,
    drop_target: bool,
    cx: &mut Context<Sidebar>,
) -> AnyElement {
    let is_collapsed = collapsed.contains(key);
    let title = label.to_string();
    let path = key.to_string();
    let menu_path = path.clone();
    let drop_move_key = drop_key.to_string();
    let drop_end_key = drop_move_key.clone();
    let chevron = if is_collapsed {
        IconName::ChevronRight
    } else {
        IconName::ChevronDown
    };
    h_flex()
        .id(SharedString::from(format!("sidebar-folder-{path}")))
        .flex_none()
        .h(px(26.))
        .mt(px(if depth == 0 { 6. } else { 0. }))
        .pr(px(4.))
        .pl(px(4. + depth as f32 * 14.))
        .gap(px(4.))
        .items_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|style| style.bg(theme::field()))
        .when(drop_target, |style| {
            style
                .bg(theme::accent_soft())
                .border_1()
                .border_color(theme::accent())
        })
        .child(
            Icon::new(chevron)
                .size(px(12.))
                .text_color(theme::text_dim()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::text_dim())
                .child(title.clone()),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .child(count.to_string()),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.collapsed_groups.remove(&path) {
                this.collapsed_groups.insert(path.clone());
            }
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.host_menu = None;
                let Some(id) = this.group_id(&menu_path, cx) else {
                    return;
                };
                this.group_menu = Some((id, event.position));
                cx.notify();
            }),
        )
        .on_drag_move(cx.listener(
            move |this, event: &DragMoveEvent<DraggedHost>, window, cx| {
                let inside = pointer_over(event.bounds, event.event.position);
                if inside {
                    cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
                    if this.drop_group.as_deref() != Some(drop_move_key.as_str()) {
                        this.drop_group = Some(drop_move_key.clone());
                        this.drop_slot = None;
                        cx.notify();
                    }
                    return;
                }
                if this.drop_group.as_deref() == Some(drop_move_key.as_str()) {
                    this.drop_group = None;
                    cx.notify();
                }
            },
        ))
        .on_drop(cx.listener(move |this, dragged: &DraggedHost, _, cx| {
            this.move_host(dragged.id, &drop_end_key, HostDropPosition::End, cx);
        }))
        .into_any_element()
}

/// Small heading over a group of sidebar rows.
fn section_label(text: &'static str) -> AnyElement {
    div()
        .flex_none()
        .h(px(26.))
        .px(px(8.))
        .pb(px(4.))
        .flex()
        .items_end()
        .text_size(px(11.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme::text_dim())
        .child(text)
        .into_any_element()
}

/// What a sidebar row says after its name. A host that is not connected
/// shows the mark of how it is reached, so the column reads as a set of
/// icons; a live session keeps plain words, since "connecting…" has no icon.
/// The mark has no tooltip of its own: the row's hover card already names the
/// type, and two tooltips on one row would race.
fn subtitle_badge(
    id: (&'static str, usize),
    status: HostStatus,
    kind: ConnectionKind,
    subtitle: SharedString,
) -> AnyElement {
    if status == HostStatus::Offline {
        return div()
            .id(id)
            .flex_none()
            .child(crate::ui::hosts::icon::connection_mark(
                kind,
                13.,
                theme::text_dim(),
            ))
            .into_any_element();
    }
    div()
        .flex_none()
        .min_w_0()
        .max_w(px(88.))
        .truncate()
        .whitespace_nowrap()
        .text_size(px(11.5))
        .text_color(theme::text_dim())
        .child(subtitle)
        .into_any_element()
}

impl Sidebar {
    /// The open session for this host, if it has one: its place in the tab
    /// order, and whether the connection is up.
    fn open_session(&self, id: &Uuid) -> Option<(usize, HostStatus)> {
        let key = id.to_string();
        self.sessions
            .iter()
            .enumerate()
            .find_map(|(index, (session_id, status))| {
                (session_id == &key).then_some((index, *status))
            })
    }

    /// One host under its group. An open session keeps its status, its close
    /// button, and its tab shortcut here, so opening it does not pull it out
    /// of the group.
    fn folder_host(
        &self,
        ui_idx: usize,
        entry: &ServerEntrySummary,
        depth: usize,
        group_key: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let opened = self.open_session(&entry.id);
        let status = opened
            .map(|(_, status)| status)
            .unwrap_or(HostStatus::Offline);
        // A live session says what it is doing; a closed one shows the mark
        // of how it is reached, drawn from its type. A dropped connection
        // says nothing: the dot is enough.
        let sub: SharedString = match status {
            HostStatus::Connecting => "connecting…".into(),
            HostStatus::Disconnected => SharedString::default(),
            HostStatus::Connected => SharedString::default(),
            HostStatus::Offline => SharedString::default(),
        };
        let shortcut = opened.and_then(|(index, _)| hints::tab_key(index));
        div()
            .flex_none()
            .pl(px(4. + (depth as f32 + 1.) * 14.))
            .child(self.host_row(
                ui_idx,
                entry,
                sub,
                status,
                opened.is_none(),
                opened.is_some(),
                shortcut,
                Some(group_key),
                cx,
            ))
            .into_any_element()
    }

    /// Groups, then the groups inside them, then the hosts that belong to
    /// this group itself. A folded group hides its children and its hosts.
    fn push_group_nodes(
        &self,
        nodes: &[GroupNode<'_>],
        depth: usize,
        ui_idx: &mut usize,
        content: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        for node in nodes {
            content.push(folder_header(
                &self.collapsed_groups,
                &node.name,
                &node.path,
                &node.path,
                depth,
                host_count(node),
                self.drop_group.as_deref() == Some(node.path.as_str()),
                cx,
            ));
            if self.collapsed_groups.contains(&node.path) {
                continue;
            }
            self.push_group_nodes(&node.children, depth + 1, ui_idx, content, cx);
            for entry in &node.hosts {
                content.push(self.folder_host(*ui_idx, entry, depth, &node.path, cx));
                *ui_idx += 1;
            }
        }
    }

    /// The way back to the full list of hosts. Selected while that list is
    /// in front. Stays full height above the scrolling connections.
    fn all_hosts_row(&self, host_count: usize, cx: &mut Context<Self>) -> AnyElement {
        let is_active = !self.local_selected && self.active_server_id.is_none();
        let text = cx.theme().foreground;
        let icon_color = if is_active {
            theme::accent()
        } else {
            cx.theme().muted_foreground
        };
        h_flex()
            .id("sidebar-all-hosts")
            .flex_none()
            .h(px(ROW_HEIGHT))
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(6.))
            .items_center()
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(text)
            .when(is_active, |el| el.bg(theme::accent_soft()))
            .when(!is_active, |el| {
                el.hover(|s| s.bg(theme::field()))
                    .active(|s| s.bg(theme::element_active()))
            })
            .child(
                Icon::empty()
                    .path("icons/servers.svg")
                    .size(px(14.))
                    .text_color(icon_color),
            )
            .child(div().flex_1().child("All hosts"))
            // On the selected fill the dim colour falls below AA contrast.
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(if is_active {
                        cx.theme().muted_foreground
                    } else {
                        theme::text_dim()
                    })
                    .child(host_count.to_string()),
            )
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::ShowAllServers)))
            .into_any_element()
    }

    /// A terminal on this computer, between All hosts and the connections.
    /// Stays full height above the scrolling list.
    fn local_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_active = self.local_selected;
        let text = cx.theme().foreground;
        let icon_color = if is_active {
            theme::accent()
        } else {
            cx.theme().muted_foreground
        };
        h_flex()
            .id("sidebar-local")
            .flex_none()
            .h(px(ROW_HEIGHT))
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(6.))
            .items_center()
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(text)
            .when(is_active, |el| el.bg(theme::accent_soft()))
            .when(!is_active, |el| {
                el.hover(|style| style.bg(theme::field()))
                    .active(|style| style.bg(theme::element_active()))
            })
            .child(
                Icon::empty()
                    .path("icons/laptop.svg")
                    .size(px(14.))
                    .text_color(icon_color),
            )
            .child(div().flex_1().child("Local"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenLocal)))
            .into_any_element()
    }

    /// A square, quiet icon button for the footer. With `action` the tooltip
    /// also shows that action's shortcut.
    fn footer_icon_button(
        &self,
        id: &'static str,
        icon: Icon,
        tooltip: &'static str,
        action: Option<&'static dyn gpui::Action>,
        hint: Option<&'static str>,
        event: fn() -> SidebarEvent,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hint = hint.filter(|_| hints::is_shown(cx));
        let muted = cx.theme().muted_foreground;
        let text = cx.theme().foreground;
        div()
            .id(id)
            .relative()
            .flex_none()
            .size(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .text_color(muted)
            .cursor_pointer()
            .hover(move |s| s.bg(theme::field()).text_color(text))
            .active(|s| s.bg(theme::element_active()))
            .tooltip(move |window, cx| {
                let tip = Tooltip::new(tooltip);
                match action {
                    Some(action) => tip.action(action, None),
                    None => tip,
                }
                .build(window, cx)
            })
            .child(icon.size(px(15.)))
            .when_some(hint, |el, keys| el.child(hints::corner_badge(keys)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(event())))
    }

    /// Track the drag pointer over the scrollable list and take one edge-step
    /// immediately. The timer below repeats the step while the pointer stays.
    fn auto_scroll_list_during_drag(
        &mut self,
        event: &DragMoveEvent<DraggedHost>,
        cx: &mut Context<Self>,
    ) {
        self.drag_pointer = Some(event.event.position);
        self.drag_scroll_bounds = Some(event.bounds);
        self.auto_scroll_step(cx);
    }

    fn start_drag_autoscroll(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(HOST_DRAG_AUTOSCROLL_INTERVAL)
                .await;
            let keep = this
                .update(cx, |view, cx| view.drag_autoscroll_tick(cx))
                .unwrap_or(false);
            if !keep {
                break;
            }
        });
        self.drag_autoscroll_task = Some(task);
    }

    fn drag_autoscroll_tick(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dragging_host.is_none() {
            return false;
        }
        self.auto_scroll_step(cx);
        true
    }

    /// While a host drag is within 24 px of the top or bottom edge, step the
    /// grouped list in that direction. The scroll offset is negative downward.
    fn auto_scroll_step(&mut self, cx: &mut Context<Self>) {
        let Some(position) = self.drag_pointer else {
            return;
        };
        let Some(bounds) = self.drag_scroll_bounds else {
            return;
        };
        if position.x < bounds.left() || position.x > bounds.right() {
            return;
        }
        let edge = px(24.);
        let step = px(12.);
        let current = self.list_scroll.offset();
        let next_y = if position.y >= bounds.top() && position.y <= bounds.top() + edge {
            (current.y + step).min(px(0.))
        } else if position.y <= bounds.bottom() && position.y >= bounds.bottom() - edge {
            (current.y - step).max(-self.list_scroll.max_offset().y)
        } else {
            current.y
        };
        if next_y != current.y {
            let mut next = current;
            next.y = next_y;
            self.list_scroll.set_offset(next);
            cx.notify();
        }
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The drag flag is set when the gesture starts and cleared on drop.
        // A drop outside a row never calls that, so the next frame, once gpui
        // has dropped the drag, takes the mark down.
        if self.dragging_host.is_some() && !cx.has_active_drag() {
            self.dragging_host = None;
            self.drop_slot = None;
            self.drop_group = None;
            self.drag_pointer = None;
            self.drag_scroll_bounds = None;
            self.drag_autoscroll_task = None;
        }
        let theme = cx.theme();
        let bg = theme.sidebar;
        let text = theme.foreground;
        let text_dim = theme::text_dim();

        let entries = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.list_entries().ok())
            .unwrap_or_default();

        let by_id: HashMap<String, &ServerEntrySummary> =
            entries.iter().map(|e| (e.id.to_string(), e)).collect();
        let open_ids: HashSet<&str> = self.sessions.iter().map(|(id, _)| id.as_str()).collect();

        let mut recents: Vec<&ServerEntrySummary> = entries
            .iter()
            .filter(|e| e.last_opened_at.is_some() && !open_ids.contains(e.id.to_string().as_str()))
            .collect();
        recents.sort_by_key(|e| std::cmp::Reverse(e.last_opened_at));
        recents.truncate(RECENT_LIMIT);

        // Connections scroll on their own. All hosts and Local stay put, or a
        // long list flexes those two rows down until the labels disappear.
        let mut content: Vec<AnyElement> = Vec::new();
        let mut ui_idx = 0usize;

        // With groups, every host stays in its group, including one that is
        // open. A flat Open list would hide that. With no groups, Open and
        // Recent stay as the short list.
        let has_groups = entries.iter().any(|entry| {
            entry
                .group_name
                .as_deref()
                .is_some_and(|name| !name.is_empty())
        });
        if has_groups {
            let (roots, ungrouped) = group_tree(entries.iter());
            self.push_group_nodes(&roots, 0, &mut ui_idx, &mut content, cx);
            if !ungrouped.is_empty() {
                content.push(folder_header(
                    &self.collapsed_groups,
                    "Ungrouped",
                    "Ungrouped",
                    "",
                    0,
                    ungrouped.len(),
                    self.drop_group.as_deref() == Some(""),
                    cx,
                ));
                if !self.collapsed_groups.contains("Ungrouped") {
                    for entry in ungrouped {
                        content.push(self.folder_host(ui_idx, entry, 0, "", cx));
                        ui_idx += 1;
                    }
                }
            }
        } else {
            if !self.sessions.is_empty() {
                content.push(section_label("Open"));
            }
            // Cmd+1 to Cmd+9 follow this order: it is the tab order.
            for (tab_index, (id, status)) in self.sessions.iter().enumerate() {
                let Some(entry) = by_id.get(id) else { continue };
                let sub: SharedString = match status {
                    HostStatus::Connected => "",
                    HostStatus::Connecting => "connecting…",
                    HostStatus::Disconnected => "",
                    HostStatus::Offline => "offline",
                }
                .into();
                let shortcut = hints::tab_key(tab_index);
                content.push(
                    self.host_row(ui_idx, entry, sub, *status, false, true, shortcut, None, cx),
                );
                ui_idx += 1;
            }
            if !recents.is_empty() {
                content.push(section_label("Recent"));
            }
            for entry in &recents {
                content.push(self.host_row(
                    ui_idx,
                    entry,
                    SharedString::default(),
                    HostStatus::Offline,
                    true,
                    false,
                    None,
                    None,
                    cx,
                ));
                ui_idx += 1;
            }
        }

        // Nothing open and nothing recent: a quiet hint, never the full catalog.
        // Folders already list every host, so they need no hint.
        if !has_groups && self.sessions.is_empty() && recents.is_empty() && !entries.is_empty() {
            content.push(
                div()
                    .flex_none()
                    .h(px(ROW_HEIGHT))
                    .px(px(8.))
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(text_dim)
                    .child("No recent hosts")
                    .into_any_element(),
            );
        }

        // The window frame sizes this and draws the resize handle. A fixed
        // width here would fight that drag.
        v_flex()
            .size_full()
            .bg(bg)
            // Capture listeners run outside-in. Rows and folder headers that
            // are valid targets overwrite this after the sidebar root sets it.
            .on_drag_move(
                cx.listener(|_, _: &DragMoveEvent<DraggedHost>, window, cx| {
                    cx.set_active_drag_cursor_style(CursorStyle::OperationNotAllowed, window);
                }),
            )
            .child(
                v_flex()
                    .flex_none()
                    .px(px(8.))
                    .child(self.all_hosts_row(entries.len(), cx))
                    .child(self.local_row(cx)),
            )
            .child(
                v_flex()
                    .id("sidebar-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    .on_drag_move(
                        cx.listener(|this, event: &DragMoveEvent<DraggedHost>, _, cx| {
                            this.auto_scroll_list_during_drag(event, cx);
                        }),
                    )
                    .pb(px(4.))
                    .px(px(8.))
                    // One block, not a column of flex items: each row would
                    // otherwise shrink to share the sidebar instead of scrolling.
                    .child(div().w_full().flex_none().children(content)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h(px(46.))
                    .px(px(8.))
                    .gap(px(4.))
                    .items_center()
                    .child(
                        h_flex()
                            .id("sb-btn-new-host")
                            .relative()
                            .flex_1()
                            .h(px(30.))
                            .px(px(10.))
                            .gap(px(6.))
                            .items_center()
                            .justify_center()
                            .rounded(px(7.))
                            .bg(theme::field())
                            .text_size(px(13.))
                            .text_color(text)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::element()))
                            .active(|s| s.bg(theme::element_active()))
                            .child(Icon::new(IconName::Plus).size(px(13.)))
                            .child(div().child("New host"))
                            .when(hints::is_shown(cx), |el| {
                                el.child(hints::corner_badge(hints::NEW_HOST))
                            })
                            .on_click(
                                cx.listener(|_, _, _, cx| {
                                    cx.emit(SidebarEvent::AddServerRequested)
                                }),
                            ),
                    )
                    .child(self.footer_icon_button(
                        "sb-btn-settings",
                        Icon::new(IconName::Settings),
                        "Settings",
                        Some(&ToggleSettings),
                        Some(hints::SETTINGS),
                        || SidebarEvent::SettingsRequested,
                        cx,
                    )),
            )
            .children(self.render_host_menu(cx))
            .children(self.render_group_menu(cx))
    }
}

impl Sidebar {
    fn kind_of(&self, id: Uuid, cx: &App) -> ConnectionKind {
        self.vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.get_entry(id).ok())
            .map(|entry| entry.kind)
            .unwrap_or(ConnectionKind::Ssh)
    }

    fn host_move_target(&self, id: Uuid, down: bool, cx: &App) -> Option<(Uuid, String, bool)> {
        let entries = self
            .vault_state
            .read(cx)
            .manager()
            .and_then(|vm| vm.list_entries().ok())
            .unwrap_or_default();
        if !entries.iter().any(|entry| {
            entry
                .group_name
                .as_deref()
                .is_some_and(|name| !name.is_empty())
        }) {
            return None;
        }
        move_target_in_sidebar_order(&flattened_host_order(&entries), id, down)
    }

    fn render_host_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (entry_id, position) = self.host_menu?;
        let kind = self.kind_of(entry_id, cx);
        let has_session = self
            .sessions
            .iter()
            .any(|(id, _)| id == &entry_id.to_string());
        let mut items = Vec::new();
        if kind.is_remote_desktop() {
            items.push(
                ContextMenuItem::new(
                    "host-menu-desktop",
                    "Open desktop",
                    cx.listener(move |this, _, _, cx| {
                        this.host_menu = None;
                        cx.emit(SidebarEvent::OpenServer(entry_id));
                        cx.notify();
                    }),
                )
                .icon(crate::ui::hosts::icon::connection_icon(kind)),
            );
        } else if kind != ConnectionKind::Sftp {
            items.push(
                ContextMenuItem::new(
                    "host-menu-terminal",
                    "Add terminal",
                    cx.listener(move |this, _, _, cx| {
                        this.host_menu = None;
                        cx.emit(SidebarEvent::OpenTerminal(entry_id));
                        cx.notify();
                    }),
                )
                .icon("icons/square-terminal.svg"),
            );
        } else {
            items.push(
                ContextMenuItem::new(
                    "host-menu-sftp",
                    "Add SFTP tab",
                    cx.listener(move |this, _, _, cx| {
                        this.host_menu = None;
                        cx.emit(SidebarEvent::OpenSftp(entry_id));
                        cx.notify();
                    }),
                )
                .icon("icons/folder-open.svg"),
            );
            items.push(
                ContextMenuItem::new(
                    "host-menu-terminal",
                    "Add terminal",
                    cx.listener(move |this, _, _, cx| {
                        this.host_menu = None;
                        cx.emit(SidebarEvent::OpenTerminal(entry_id));
                        cx.notify();
                    }),
                )
                .icon("icons/square-terminal.svg"),
            );
        }
        if kind == ConnectionKind::Ssh {
            items.push(
                ContextMenuItem::new(
                    "host-menu-sftp",
                    "Add SFTP tab",
                    cx.listener(move |this, _, _, cx| {
                        this.host_menu = None;
                        cx.emit(SidebarEvent::OpenSftp(entry_id));
                        cx.notify();
                    }),
                )
                .icon("icons/folder-open.svg"),
            );
        }
        if let Some((target, target_group, after)) = self.host_move_target(entry_id, false, cx) {
            items.push(ContextMenuItem::new(
                "host-menu-move-up",
                "Move up",
                cx.listener(move |this, _, _, cx| {
                    this.host_menu = None;
                    this.move_host(
                        entry_id,
                        &target_group,
                        HostDropPosition::Row { target, after },
                        cx,
                    );
                }),
            ));
        }
        if let Some((target, target_group, after)) = self.host_move_target(entry_id, true, cx) {
            items.push(ContextMenuItem::new(
                "host-menu-move-down",
                "Move down",
                cx.listener(move |this, _, _, cx| {
                    this.host_menu = None;
                    this.move_host(
                        entry_id,
                        &target_group,
                        HostDropPosition::Row { target, after },
                        cx,
                    );
                }),
            ));
        }
        items.push(
            ContextMenuItem::new(
                "host-menu-edit",
                "Edit",
                cx.listener(move |this, _, _, cx| {
                    this.host_menu = None;
                    cx.emit(SidebarEvent::EditServerRequested(entry_id));
                    cx.notify();
                }),
            )
            .icon("icons/pen-line.svg"),
        );
        items.push(
            ContextMenuItem::new(
                "host-menu-export",
                "Export",
                cx.listener(move |this, _, _, cx| {
                    this.host_menu = None;
                    cx.emit(SidebarEvent::ExportRequested(ExportScope::Connection(
                        entry_id,
                    )));
                    cx.notify();
                }),
            )
            .icon("icons/upload.svg"),
        );
        items.push(
            ContextMenuItem::new(
                "host-menu-duplicate",
                "Duplicate",
                cx.listener(move |this, _, _, cx| {
                    this.host_menu = None;
                    cx.emit(SidebarEvent::DuplicateServerRequested(entry_id));
                    cx.notify();
                }),
            )
            .icon("icons/clipboard-copy.svg"),
        );
        if has_session {
            items.push(
                ContextMenuItem::new(
                    "host-menu-close",
                    "Close session",
                    cx.listener(move |this, _, _, cx| {
                        this.host_menu = None;
                        cx.emit(SidebarEvent::CloseServer(entry_id));
                        cx.notify();
                    }),
                )
                .icon("icons/x.svg"),
            );
        }
        items.extend(
            sharing::menu_choices(&self.vault_state, entry_id, cx)
                .into_iter()
                .enumerate()
                .map(|(choice_ix, (label, target))| {
                    ContextMenuItem::new(
                        ("host-menu-share", choice_ix),
                        label,
                        cx.listener(move |this, _, _, cx| {
                            this.host_menu = None;
                            sharing::set_shared(&this.vault_state, entry_id, target, cx);
                            cx.notify();
                        }),
                    )
                }),
        );
        items.push(
            ContextMenuItem::new(
                "host-menu-delete",
                "Delete",
                cx.listener(move |this, _, _, cx| {
                    this.host_menu = None;
                    cx.emit(SidebarEvent::DeleteServerRequested(entry_id));
                    cx.notify();
                }),
            )
            .icon("icons/trash.svg")
            .danger(),
        );
        Some(
            ContextMenu::new(
                "sidebar-host-menu",
                position,
                Anchor::TopLeft,
                cx.listener(|this, _, _, cx| {
                    this.host_menu = None;
                    cx.notify();
                }),
                items,
            )
            .into_any_element(),
        )
    }

    fn group_id(&self, path: &str, cx: &App) -> Option<Uuid> {
        self.vault_state.read(cx).manager().and_then(|vault| {
            vault
                .list_group_paths()
                .into_iter()
                .find(|(_, name)| name == path)
                .map(|(id, _)| id)
        })
    }

    fn render_group_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (group_id, position) = self.group_menu?;
        Some(
            ContextMenu::new(
                "sidebar-group-menu",
                position,
                Anchor::TopLeft,
                cx.listener(|this, _, _, cx| {
                    this.group_menu = None;
                    cx.notify();
                }),
                vec![ContextMenuItem::new(
                    "group-menu-export",
                    "Export group",
                    cx.listener(move |this, _, _, cx| {
                        this.group_menu = None;
                        cx.emit(SidebarEvent::ExportRequested(ExportScope::Group(group_id)));
                        cx.notify();
                    }),
                )
                .icon("icons/upload.svg")],
            )
            .into_any_element(),
        )
    }
}

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// What the hover card says about one host. Empty facts are left out.
#[derive(Clone)]
struct HostDetail {
    name: String,
    address: String,
    lines: Vec<(&'static str, String)>,
}

fn host_address(entry: &ServerEntrySummary) -> String {
    gssh::vault::endpoint_label(entry.kind, &entry.username, &entry.host, entry.port)
}

fn status_label(status: HostStatus) -> &'static str {
    match status {
        HostStatus::Connected => "Connected",
        HostStatus::Connecting => "Connecting",
        HostStatus::Disconnected => "Disconnected",
        HostStatus::Offline => "Not connected",
    }
}

fn proxy_route(choice: ProxyChoice, proxies: Vec<gssh::vault::ProxyDefSummary>) -> Option<String> {
    match choice {
        ProxyChoice::Default => None,
        ProxyChoice::Direct => Some("Direct".into()),
        ProxyChoice::Use(id) => Some(
            proxies
                .into_iter()
                .find(|proxy| proxy.id == id)
                .map(|proxy| proxy.name)
                .unwrap_or_else(|| "Proxy".into()),
        ),
    }
}

fn host_detail(
    entry: &ServerEntrySummary,
    status: HostStatus,
    route: Option<String>,
    now: i64,
) -> HostDetail {
    let name = if entry.label.is_empty() {
        entry.host.clone()
    } else {
        entry.label.clone()
    };
    let mut lines = vec![
        ("Status", status_label(status).to_string()),
        ("Type", entry.kind.label().to_string()),
    ];
    if let Some(os) = entry.os.as_ref().filter(|os| !os.trim().is_empty()) {
        lines.push(("System", os.clone()));
    }
    if let Some(folder) = entry
        .group_name
        .as_ref()
        .filter(|name| !name.trim().is_empty())
    {
        lines.push(("Folder", folder.clone()));
    }
    if !entry.tag_names.is_empty() {
        lines.push(("Tags", entry.tag_names.join(", ")));
    }
    if let Some(team) = entry
        .team_name
        .as_ref()
        .filter(|name| !name.trim().is_empty())
    {
        lines.push(("Shared", team.clone()));
    }
    if let Some(opened) = entry.last_opened_at {
        lines.push(("Opened", relative_time(opened, now)));
    }
    if let Some(route) = route {
        lines.push(("Route", route));
    }
    HostDetail {
        name,
        address: host_address(entry),
        lines,
    }
}

fn host_detail_card(detail: &HostDetail, cx: &gpui::App) -> impl gpui::IntoElement {
    let fg = cx.theme().popover_foreground;
    let muted = cx.theme().muted_foreground;
    v_flex()
        .w(px(220.))
        .gap(px(8.))
        .py(px(4.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(fg)
                .child(detail.name.clone()),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(muted)
                .child(detail.address.clone()),
        )
        .child(
            v_flex()
                .gap(px(4.))
                .children(detail.lines.iter().map(|(label, value)| {
                    h_flex()
                        .gap(px(12.))
                        .items_start()
                        .child(
                            div()
                                .w(px(64.))
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(*label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(fg)
                                .child(value.clone()),
                        )
                })),
        )
}

/// Compact relative-time label ("just now", "5m ago", "yesterday", "3d ago").
pub(crate) fn relative_time(ts: i64, now: i64) -> String {
    let d = (now - ts).max(0);
    if d < 60 {
        "just now".to_string()
    } else if d < 3_600 {
        format!("{}m ago", d / 60)
    } else if d < 86_400 {
        format!("{}h ago", d / 3_600)
    } else if d < 172_800 {
        "yesterday".to_string()
    } else if d < 604_800 {
        format!("{}d ago", d / 86_400)
    } else {
        format!("{}w ago", d / 604_800)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    fn entry(label: &str, group: Option<&str>) -> ServerEntrySummary {
        ServerEntrySummary {
            id: Uuid::new_v4(),
            label: label.to_string(),
            host: "example".to_string(),
            port: 22,
            username: "me".to_string(),
            kind: ConnectionKind::Ssh,
            os: None,
            last_opened_at: None,
            sort_order: 0,
            group_name: group.map(str::to_string),
            tag_names: Vec::new(),
            team_name: None,
            proxy: gssh::vault::ProxyChoice::Default,
        }
    }

    fn host_names<'a>(entries: &[&'a ServerEntrySummary]) -> Vec<&'a str> {
        entries
            .iter()
            .map(|entry| host_display_name(entry))
            .collect()
    }

    #[test]
    fn hosts_nest_under_each_group_in_the_path() {
        let mut by_address = entry("", Some("Work"));
        by_address.host = "aaa".to_string();
        let entries = vec![
            entry("zeta", Some("Work")),
            entry("web", Some("Work / EU")),
            entry("alpha", None),
            by_address,
            entry("beta", Some("Personal")),
            entry("api", Some("Work / EU")),
            entry("gamma", Some("")),
        ];
        let (roots, ungrouped) = group_tree(entries.iter());
        let names: Vec<&str> = roots.iter().map(|node| node.name.as_str()).collect();
        assert_eq!(names, ["Personal", "Work"]);

        let personal = &roots[0];
        assert!(personal.children.is_empty());
        assert_eq!(host_names(&personal.hosts), ["beta"]);

        let work = &roots[1];
        assert_eq!(work.path, "Work");
        // An empty label sorts by the address, ahead of "zeta".
        assert_eq!(host_names(&work.hosts), ["aaa", "zeta"]);
        assert_eq!(work.children.len(), 1);
        let eu = &work.children[0];
        assert_eq!(eu.name, "EU");
        assert_eq!(eu.path, "Work / EU");
        assert_eq!(host_names(&eu.hosts), ["api", "web"]);
        assert_eq!(host_count(work), 4);

        assert_eq!(host_names(&ungrouped), ["alpha", "gamma"]);

        let visual: Vec<&str> = flattened_host_order(&entries)
            .into_iter()
            .map(|(id, _)| {
                entries
                    .iter()
                    .find(|entry| entry.id == id)
                    .map(host_display_name)
                    .unwrap()
            })
            .collect();
        assert_eq!(
            visual,
            ["beta", "api", "web", "aaa", "zeta", "alpha", "gamma"]
        );
    }

    #[test]
    fn a_placed_host_leads_its_folder_and_an_unset_one_follows_by_name() {
        let mut first = entry("zeta", Some("Work"));
        first.sort_order = 1;
        let mut second = entry("alpha", Some("Work"));
        second.sort_order = 2;
        let third = entry("mid", Some("Work"));
        let entries = vec![third, second, first];
        let (roots, _) = group_tree(entries.iter());
        assert_eq!(host_names(&roots[0].hosts), ["zeta", "alpha", "mid"]);
    }

    fn uid(n: u8) -> Uuid {
        Uuid::from_u128(n as u128)
    }

    #[test]
    fn a_drag_lands_on_the_half_of_the_row_it_was_dropped_on() {
        let (a, b, c) = (uid(1), uid(2), uid(3));
        let ids = [a, b, c];
        assert_eq!(place_host(&ids, a, b, true).unwrap(), vec![b, a, c]);
        assert!(place_host(&ids, a, b, false).is_none());
        assert_eq!(place_host(&ids, c, a, false).unwrap(), vec![c, a, b]);
        assert_eq!(place_host(&ids, c, a, true).unwrap(), vec![a, c, b]);
        assert!(place_host(&ids, a, a, true).is_none());
    }

    #[test]
    fn a_drag_rewrites_only_the_moved_host_when_a_gap_can_hold_it() {
        let (a, b, c) = (uid(1), uid(2), uid(3));
        let placed = [(a, 1024), (b, 2048), (c, 3072)];
        assert_eq!(
            orders_after_move(&placed, a, b, true).unwrap(),
            vec![(a, 2560)]
        );
        assert_eq!(
            orders_after_move(&placed, c, a, false).unwrap(),
            vec![(c, 512)]
        );

        // The unset host stays at the end, so the moved host only needs a
        // rank after its new neighbor.
        let with_unset = [(a, 1024), (b, 2048), (c, 0)];
        assert_eq!(
            orders_after_move(&with_unset, a, b, true).unwrap(),
            vec![(a, 3072)]
        );
        // An unset host dropped above a placed one only needs its own rank.
        assert_eq!(
            orders_after_move(&with_unset, c, a, false).unwrap(),
            vec![(c, 512)]
        );

        // Past an unset host, one rank cannot say "after the unnamed tail".
        let full = orders_after_move(&with_unset, a, c, true).unwrap();
        assert_eq!(full, vec![(b, 1024), (c, 2048), (a, 3072)]);
    }

    #[test]
    fn move_commands_target_the_adjacent_sidebar_row_across_folders() {
        let (a, b, c) = (uid(1), uid(2), uid(3));
        let order = vec![
            (a, "one".to_string()),
            (b, "two".to_string()),
            (c, "two".to_string()),
        ];
        assert_eq!(
            move_target_in_sidebar_order(&order, b, false).unwrap(),
            (a, "one".to_string(), false)
        );
        assert_eq!(
            move_target_in_sidebar_order(&order, b, true).unwrap(),
            (c, "two".to_string(), true)
        );
        assert!(move_target_in_sidebar_order(&order, a, false).is_none());
        assert!(move_target_in_sidebar_order(&order, c, true).is_none());
    }

    #[test]
    fn a_cross_folder_drag_inserts_at_the_target_row() {
        let (a, b, incoming) = (uid(1), uid(2), uid(9));
        let ids = [a, b];
        assert_eq!(
            place_host(&ids, incoming, a, false).unwrap(),
            vec![incoming, a, b]
        );
        assert_eq!(
            place_host(&ids, incoming, a, true).unwrap(),
            vec![a, incoming, b]
        );

        let placed = [(a, 1024), (b, 2048)];
        assert_eq!(
            orders_after_move(&placed, incoming, a, false).unwrap(),
            vec![(incoming, 512)]
        );
        assert_eq!(
            orders_after_move(&placed, incoming, a, true).unwrap(),
            vec![(incoming, 1536)]
        );
    }

    #[test]
    fn a_header_drop_appends_to_the_target_folder() {
        let (a, b, incoming) = (uid(1), uid(2), uid(9));
        assert_eq!(
            place_host_at_end(&[a, b], incoming).unwrap(),
            vec![a, b, incoming]
        );
        assert!(place_host_at_end(&[a, b], b).is_none());
        assert_eq!(place_host_at_end(&[a, b], a).unwrap(), vec![b, a]);

        let placed = [(a, 1024), (b, 2048)];
        assert_eq!(
            orders_after_append(&placed, incoming).unwrap(),
            vec![(incoming, 3072)]
        );
        assert_eq!(
            orders_after_append(&[], incoming).unwrap(),
            vec![(incoming, 1024)]
        );
    }

    #[test]
    fn the_hover_card_names_the_address_and_skips_empty_facts() {
        let mut host = entry("web", Some("Prod"));
        host.port = 2222;
        host.os = Some("Ubuntu".into());
        host.tag_names = vec!["db".into(), "eu".into()];
        host.last_opened_at = Some(1_000);
        let detail = host_detail(&host, HostStatus::Connected, Some("Direct".into()), 1_030);
        assert_eq!(detail.name, "web");
        assert_eq!(detail.address, "me@example:2222");
        assert_eq!(
            detail.lines,
            vec![
                ("Status", "Connected".into()),
                ("Type", "SSH".into()),
                ("System", "Ubuntu".into()),
                ("Folder", "Prod".into()),
                ("Tags", "db, eu".into()),
                ("Opened", "just now".into()),
                ("Route", "Direct".into()),
            ]
        );

        let bare = entry("", None);
        let detail = host_detail(&bare, HostStatus::Offline, None, 0);
        assert_eq!(detail.name, "example");
        assert_eq!(detail.address, "me@example");
        assert_eq!(
            detail.lines,
            vec![("Status", "Not connected".into()), ("Type", "SSH".into()),]
        );
    }

    #[test]
    fn dragging_the_right_edge_right_widens_the_sidebar() {
        let drag = SidebarResize {
            start_x: Rc::new(Cell::new(Some(400.))),
            start_width: 232.,
        };
        assert_eq!(drag.width_at(460.), 292.);
        assert_eq!(drag.width_at(340.), 172.);
    }

    #[test]
    fn sidebar_width_stays_between_the_session_and_the_cap() {
        assert_eq!(clamp_sidebar_width(100., 1600.), SIDEBAR_MIN_WIDTH);
        assert_eq!(clamp_sidebar_width(2000., 1600.), SIDEBAR_MAX_WIDTH);
        assert_eq!(clamp_sidebar_width(320., 1600.), 320.);
        assert_eq!(clamp_sidebar_width(400., 700.), 280.);
        assert_eq!(clamp_sidebar_width(f32::NAN, 1600.), SIDEBAR_WIDTH);
    }

    #[test]
    fn the_first_drag_in_a_folder_gives_every_host_a_place() {
        let (a, b, c) = (uid(1), uid(2), uid(3));
        let unset = [(a, 0), (b, 0), (c, 0)];
        assert_eq!(
            orders_after_move(&unset, c, a, false).unwrap(),
            vec![(c, 1024), (a, 2048), (b, 3072)]
        );
    }
}
