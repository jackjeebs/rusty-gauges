use crate::config::Settings;
use crate::layout::{GREY, Layout as AppLayout};
use crate::gpu::GpuInfo;
use crate::metrics::{format_bps, format_uptime, History, NetInfo, Snapshot};
use crate::ui_gauges::{
    draw_gauge, CPU_BASE, draw_sparkline_multi, GaugeSpec, GPU_BASES, RAM_BASE, DUAL_LEFT_COLOR,
    DUAL_RIGHT_COLOR,
};
use egui::{pos2, vec2, Align, Align2, Color32, FontFamily, FontId, Frame, Id, Layout, Margin, Rect, RichText, Sense, Slider, Stroke, Ui, ViewportCommand};
use std::time::Duration;
const COLS: usize = 4;

fn gauge_target_from_pointer(
    pointer: egui::Pos2,
    origin_rect: Rect,
    cell_w: f32,
    cell_h: f32,
    cols: usize,
    rows: usize,
    len: usize,
) -> Option<usize> {
    let col_f = ((pointer.x - origin_rect.min.x) / cell_w).floor();
    let row_f = ((pointer.y - origin_rect.min.y) / cell_h).floor();
    if !(0.0..cols as f32).contains(&col_f) || !(0.0..rows as f32).contains(&row_f) {
        return None;
    }
    let col = col_f as usize;
    let row = row_f as usize;
    let idx = row * cols + col;
    if idx >= len {
        return None;
    }
    Some(idx)
}

#[derive(Clone)]
enum SparkRow<'a> {
    Detail {
        title: String,
        sub: String,
        right: String,
        history_id: String,
        color: Color32,
    },
    Disk(&'a crate::metrics::DiskInfo),
    Net(&'a crate::metrics::NetInfo),
}

impl SparkRow<'_> {
    fn id(&self) -> String {
        match self {
            SparkRow::Detail { history_id, .. } => history_id.clone(),
            SparkRow::Disk(disk) => format!("disk:{}:io", disk.name),
            SparkRow::Net(net) => format!("net:{}:io", net.name),
        }
    }
}

/// Neighbour-shifted rect for drag-reorder preview: cells between origin
/// and target shift one slot toward origin; all other cells keep their
/// base rect. The dragged cell itself is handled by the caller (ghost).
/// Out-of-range origin/target (stale drag) returns the base rect.
pub(crate) fn shifted_rect(base: &[Rect], i: usize, origin: usize, target: usize) -> Rect {
    if origin >= base.len() || target >= base.len() || i >= base.len() {
        return base.get(i).copied().unwrap_or(Rect::from_min_max(pos2(0.0, 0.0), pos2(0.0, 0.0)));
    }
    if origin < target && i > origin && i <= target {
        base[i - 1]
    } else if target < origin && i >= target && i < origin {
        base[i + 1]
    } else {
        base[i]
    }
}

/// True when a stored drag still refers to the id at its origin index
/// in the current display list. A stale drag falls back to base rects.
pub(crate) fn drag_is_current(display_ids: &[String], drag_id: Option<&str>, origin_idx: Option<usize>) -> bool {
    match (drag_id, origin_idx) {
        (Some(id), Some(idx)) => display_ids.get(idx).is_some_and(|current| current.as_str() == id),
        _ => false,
    }
}

pub(crate) fn clamp_ghost_rect(
    pointer: egui::Pos2,
    grab_offset: egui::Vec2,
    width: f32,
    height: f32,
    bounds: Rect,
) -> Rect {
    let max_x = (bounds.right() - width).max(bounds.left());
    let max_y = (bounds.bottom() - height).max(bounds.top());
    let min_x = (pointer - grab_offset).x.clamp(bounds.left(), max_x);
    let min_y = (pointer - grab_offset).y.clamp(bounds.top(), max_y);
    Rect::from_min_size(pos2(min_x, min_y), vec2(width, height))
}

/// Shared drag-reorder preview: compute desired rects (ghost at pointer,
/// neighbours shifted) plus whether a placeholder at the target is needed.
///
/// Returns `(desired, placeholder_present, drag_active)`. `drag_active` is
/// false only for a stale drag (stored id no longer at its origin, or
/// target out of range); callers clear their drag temp state then, exactly
/// as before. A drag missing pointer/target/grab is not stale: desired
/// falls back to base rects but `drag_active` stays true for pass 2.
pub(crate) fn drag_preview(
    cells: &[(String, Rect)],
    drag_id: Option<&str>,
    origin_idx: Option<usize>,
    target_idx: Option<usize>,
    pointer: Option<egui::Pos2>,
    grab_offset: Option<egui::Vec2>,
    ghost_size: egui::Vec2,
) -> (Vec<(String, Rect)>, bool, bool) {
    let base: Vec<(String, Rect)> = cells.to_vec();
    if drag_id.is_some()
        && (!drag_is_current(&display_ids_of(cells), drag_id, origin_idx)
            || target_idx.is_some_and(|t| t >= cells.len()))
    {
        return (base, false, false);
    }
    let (Some(dragged_id), Some(origin_idx), Some(grab_offset), Some(p), Some(target_idx)) =
        (drag_id, origin_idx, grab_offset, pointer, target_idx)
    else {
        return (base, false, drag_id.is_some());
    };
    let ghost_bounds = cells.iter().fold(None, |acc: Option<Rect>, (_, r)| {
        Some(match acc {
            Some(prev) => Rect::from_min_max(
                egui::pos2(prev.min.x.min(r.min.x), prev.min.y.min(r.min.y)),
                egui::pos2(prev.max.x.max(r.max.x), prev.max.y.max(r.max.y)),
            ),
            None => *r,
        })
    });
    let base_rects: Vec<Rect> = cells.iter().map(|c| c.1).collect();
    let mut desired = Vec::with_capacity(cells.len() + 1);
    for (i, (id, _base_rect)) in cells.iter().enumerate() {
        let rect = if id == dragged_id {
            match ghost_bounds {
                Some(bounds) => clamp_ghost_rect(p, grab_offset, ghost_size.x, ghost_size.y, bounds),
                None => Rect::from_min_size(p - grab_offset, ghost_size),
            }
        } else {
            shifted_rect(&base_rects, i, origin_idx, target_idx)
        };
        desired.push((id.clone(), rect));
    }
    let mut placeholder_present = false;
    if target_idx != origin_idx {
        if let Some(target_cell) = cells.get(target_idx) {
            placeholder_present = true;
            desired.push(("__placeholder__".to_string(), target_cell.1));
        }
    }
    (desired, placeholder_present, true)
}

fn display_ids_of(cells: &[(String, Rect)]) -> Vec<String> {
    cells.iter().map(|(id, _)| id.clone()).collect()
}

// ---- Shared pass-1/pass-2 drag boilerplate ----
// Temp keys are `{prefix}_id` / `{prefix}_index` / `{prefix}_grab_offset`:
// "drag_gauge" (expanded gauges), "spark_drag" (sparklines),
// "mini_reorder_drag" (mini reorder). Callers keep only layout and the
// row-specific reorder mutation on drag_stopped / drawing in pass 2.

fn drag_temp_id(prefix: &str, suffix: &str) -> Id {
    Id::new(format!("{prefix}_{suffix}"))
}

pub(crate) fn record_drag_start(ui: &mut Ui, prefix: &str, id: String, idx: usize, cell_rect: Rect) {
    let origin = ui
        .input(|i| i.pointer.press_origin())
        .unwrap_or(cell_rect.min);
    let grab_offset = origin - cell_rect.min;
    ui.data_mut(|d| {
        d.insert_temp(drag_temp_id(prefix, "id"), id);
        d.insert_temp(drag_temp_id(prefix, "index"), idx);
        d.insert_temp(drag_temp_id(prefix, "grab_offset"), grab_offset);
    });
}

pub(crate) fn clear_drag_state(ui: &mut Ui, prefix: &str) {
    ui.data_mut(|d| {
        d.remove::<String>(drag_temp_id(prefix, "id"));
        d.remove::<usize>(drag_temp_id(prefix, "index"));
        d.remove::<egui::Vec2>(drag_temp_id(prefix, "grab_offset"));
    });
}

/// Read the dragged id and clear all drag temps (pass-1 drag_stopped).
pub(crate) fn take_dragged_id(ui: &mut Ui, prefix: &str) -> Option<String> {
    let dragged = ui.data(|d| d.get_temp::<String>(drag_temp_id(prefix, "id")));
    clear_drag_state(ui, prefix);
    dragged
}

#[derive(Default)]
pub(crate) struct DragState {
    pub drag_id: Option<String>,
    pub drag_index: Option<usize>,
    pub drag_grab_offset: Option<egui::Vec2>,
    pub pointer: Option<egui::Pos2>,
}

/// Read drag temps + pointer. A stored drag with no pointer down is
/// stale: clear the temps and report no drag.
pub(crate) fn read_drag_state(ui: &mut Ui, prefix: &str) -> DragState {
    let mut state = DragState {
        drag_id: ui.data(|d| d.get_temp(drag_temp_id(prefix, "id"))),
        drag_index: ui.data(|d| d.get_temp(drag_temp_id(prefix, "index"))),
        drag_grab_offset: ui.data(|d| d.get_temp(drag_temp_id(prefix, "grab_offset"))),
        pointer: ui.input(|i| i.pointer.latest_pos()),
    };
    if state.drag_id.is_some() && !ui.input(|i| i.pointer.any_down()) {
        clear_drag_state(ui, prefix);
        state = DragState::default();
    }
    state
}

/// Run `drag_preview` for `state`; a stale (inactive) drag clears the
/// temps and reports `drag_id: None`, as callers did inline before.
pub(crate) fn compute_drag_preview(
    ui: &mut Ui,
    cells: &[(String, Rect)],
    prefix: &str,
    mut state: DragState,
    target_idx: Option<usize>,
    ghost_size: egui::Vec2,
) -> (Vec<(String, Rect)>, bool, DragState) {
    let (desired, placeholder_present, drag_active) = drag_preview(
        cells,
        state.drag_id.as_deref(),
        state.drag_index,
        target_idx,
        state.pointer,
        state.drag_grab_offset,
        ghost_size,
    );
    if !drag_active {
        state.drag_id = None;
        clear_drag_state(ui, prefix);
    }
    (desired, placeholder_present, state)
}

fn gauge_visibility_checkbox(
    ui: &mut Ui,
    spec: &GaugeSpec,
    settings: &mut Settings,
    dragging: bool,
) {
    ui.push_id(spec.id.clone(), |ui| {
        let mut visible = !settings.is_gauge_hidden(&spec.id);
        let resp = ui.checkbox(&mut visible, "");
        if resp.changed() {
            settings.set_gauge_hidden(&spec.id, !visible);
        }
        if !dragging && resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
        }
    });
}

pub fn show(
    ui: &mut Ui,
    snap: &Snapshot,
    gpus: &[GpuInfo],
    specs: &[GaugeSpec],
    history: &History,
    settings: &mut Settings,
    expand_state: &mut bool,
    show_settings: &mut bool,
    show_about: &mut bool,
    pin_locked: &mut bool,
    pending_click_through: &mut Option<bool>,
    layout: &mut AppLayout,
    mini_reorder: &mut bool,
    mini_reorder_order: &mut Vec<String>,
) -> f32 {
    let ctx = ui.ctx().clone();
    let avail0 = ui.available_rect_before_wrap();
    let (border_rect, border_resp) = ui.allocate_exact_size(
        vec2(avail0.width(), layout.h(12.0)),
        if *pin_locked { Sense::hover() } else { Sense::drag() },
    );
    if !*pin_locked {
        ui.painter().rect_filled(border_rect, egui::CornerRadius::ZERO, Color32::from_rgb(30, 36, 56));
        if border_resp.drag_started() {
            ui.data_mut(|d| d.insert_temp(Id::new("window_drag_active"), true));
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if border_resp.drag_stopped() {
            ui.data_mut(|d| d.insert_temp(Id::new("window_drag_active"), false));
        }
    }
    let below_rect = Rect::from_min_max(pos2(avail0.min.x, avail0.min.y + layout.h(12.0)), avail0.max);
    let order = settings.reorder_ids(
        &specs.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
    );
    if settings.gauge_order.is_empty() {
        settings.set_gauge_order(order.clone());
    }
    let ordered: Vec<GaugeSpec> = order
        .iter()
        .filter_map(|id| specs.iter().find(|s| &s.id == id).cloned())
        .collect();
    let height = if *show_settings {
        let avail = below_rect;
        let left_w = layout.expanded_w() - layout.w(24.0);
        let left_rect = Rect::from_min_max(
            avail.min,
            egui::pos2(avail.min.x + left_w, avail.max.y),
        );
        let gap = layout.w(15.0);
        let right_rect = Rect::from_min_max(
            egui::pos2(left_rect.max.x + gap, avail.min.y),
            egui::pos2(left_rect.max.x + gap + (layout.settings_w() - gap), avail.max.y),
        );
        let mut left_h = 0.0f32;
        let mut right_h = 0.0f32;
        ui.horizontal(|ui| {
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(left_rect).layout(Layout::top_down(Align::Min)), |ui| {
                left_h = show_main_column(
                    ui,
                    snap,
                    gpus,
                    &ordered,
                    history,
                    &mut *settings,
                    &mut *expand_state,
                    &mut *show_settings,
                    &mut *show_about,
                    &mut *pin_locked,
                    &mut *pending_click_through,
                    &mut *layout,
                );
            });
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(right_rect).layout(Layout::top_down(Align::Min)), |ui| {
                right_h = show_settings_panel(
                    ui,
                    snap,
                    gpus,
                    &mut *settings,
                    &mut *layout,
                    &mut *expand_state,
                    &mut *mini_reorder,
                    &mut *mini_reorder_order,
                );
            });
        });
        left_h.max(right_h)
    } else {
        show_main_column(
            ui,
            snap,
            gpus,
            &ordered,
            history,
            settings,
            expand_state,
            show_settings,
            show_about,
            pin_locked,
            pending_click_through,
            layout,
        )
    };
    let win = ui.ctx()
        .input(|i| i.viewport().inner_rect)
        .map(|r| egui::Rect::from_min_size(egui::pos2(0.0, 0.0), r.size()))
        .unwrap_or_else(|| {
            let avail = ui.available_rect_before_wrap();
            egui::Rect::from_min_max(
                avail.min - egui::vec2(layout.w(12.0), 0.0),
                avail.max + egui::vec2(layout.w(12.0), layout.h(12.0)),
            )
        });
    crate::layout::corner_handles(ui, win, layout, true, 0, *pin_locked, *show_settings, false);
    height
}

fn show_main_column(
    ui: &mut Ui,
    snap: &Snapshot,
    gpus: &[GpuInfo],
    ordered: &[GaugeSpec],
    history: &History,
    settings: &mut Settings,
    expand_state: &mut bool,
    show_settings: &mut bool,
    show_about: &mut bool,
    pin_locked: &mut bool,
    pending_click_through: &mut Option<bool>,
    layout: &mut AppLayout,
) -> f32 {
    let ctx = ui.ctx().clone();

    // ---- Header ----
    // Title centered between the pin button and the buttons.
    let (header_rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), layout.h(28.0)),
        Sense::hover(),
    );
    let mut title_resp = None;
    let title_sense = if *pin_locked { Sense::hover() } else { Sense::drag() };
    let btn_side = layout.h(28.0);
    let btn_area_w = 4.0 * btn_side + 3.0 * layout.f(8.0);
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                egui::pos2(header_rect.min.x + layout.w(28.0), header_rect.top()),
                egui::pos2(header_rect.right() - btn_area_w, header_rect.max.y),
            ))
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            let title = RichText::new("Rusty Gauges").strong().size(layout.f(20.0)).color(Color32::from_rgb(46, 204, 113));
            title_resp = Some(ui.add(egui::Label::new(title).sense(title_sense)));
        },
    );
    if title_resp.as_ref().is_some_and(|r| r.drag_started()) {
        ui.data_mut(|d| d.insert_temp(Id::new("window_drag_active"), true));
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if title_resp.as_ref().is_some_and(|r| r.drag_stopped()) {
        ui.data_mut(|d| d.insert_temp(Id::new("window_drag_active"), false));
    }
    let btn_rect = Rect::from_min_max(
        egui::pos2(header_rect.right() - btn_area_w, header_rect.top()),
        header_rect.max,
    );
    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(btn_rect).layout(Layout::right_to_left(Align::Center)),
        |ui| {
            let btn_size = egui::vec2(btn_side, btn_side);
            if ui.add(egui::Button::new("X").min_size(btn_size)).clicked() { ctx.send_viewport_cmd(ViewportCommand::Close); }
            if ui.add(egui::Button::new("—").min_size(btn_size)).clicked() { *expand_state = false; }
            if ui.add(egui::Button::new("⚙").min_size(btn_size)).clicked() { *show_settings = !*show_settings; }
            if ui.add(egui::Button::new("?").min_size(btn_size)).clicked() { *show_about = true; }
        },
    );
    let pin_rect = Rect::from_min_max(header_rect.min, header_rect.min + egui::vec2(layout.w(28.0), layout.h(28.0)));
    let pin_disabled = *show_settings;
    if !*pin_locked && !pin_disabled {
        let pin_resp = ui.interact(pin_rect, Id::new("expanded_pin"), Sense::click());
        let pin_resp = pin_resp.on_hover_text("Right-click to pin the window");
        if pin_resp.secondary_clicked() {
            *pin_locked = true;
            *pending_click_through = Some(true);
        }
    }
    let pin_center = pin_rect.center();
    crate::ui_gauges::draw_pin(ui, pin_center, *pin_locked, pin_disabled, layout.u());
    // ---- Gauge grid (4 per row) ----
    ui.add_space(layout.h(8.0));
    let display: Vec<&GaugeSpec> = if *show_settings {
        ordered.iter().collect()
    } else {
        ordered
            .iter()
            .filter(|spec| !settings.is_gauge_hidden(&spec.id))
            .collect()
    };
    let display_ids: Vec<String> = display.iter().map(|spec| spec.id.clone()).collect();
    let avail_w = ui.available_width();
    let cell_w = (avail_w / COLS as f32).max(layout.f(40.0));
    let gauge_size = (cell_w - layout.w(8.0)).min(layout.f(72.0)).max(layout.f(24.0));
    let cell_h = gauge_size + layout.f(16.0);
    // Pass 1 (flow reservation): reserve the original slots so window-height
    // measurement is untouched. Drag events are handled immediately here;
    // visuals are rendered in pass 2 at animated rects.
    let mut cells: Vec<(GaugeSpec, usize, Rect)> = Vec::new();
    let mut first_cell_rect: Option<Rect> = None;
    let rows = display.chunks(COLS).len();
    for (row_idx, chunk) in display.chunks(COLS).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (col_idx, spec) in chunk.iter().enumerate() {
                let idx_global = row_idx * COLS + col_idx;
                let (cell_rect, resp) = ui.allocate_exact_size(
                    vec2(cell_w, cell_h),
                    if *show_settings { Sense::drag() } else { Sense::click() },
                );
                if first_cell_rect.is_none() {
                    first_cell_rect = Some(cell_rect);
                }
                if *show_settings && resp.drag_started() {
                    record_drag_start(ui, "drag_gauge", spec.id.clone(), idx_global, cell_rect);
                }
                if *show_settings && resp.drag_stopped() {
                    if let Some(dragged) = take_dragged_id(ui, "drag_gauge") {
                        if !display_ids.is_empty() {
                            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                                let origin_rect = first_cell_rect.unwrap_or(cell_rect);
                                if let Some(target_idx) = gauge_target_from_pointer(
                                    p,
                                    origin_rect,
                                    cell_w,
                                    cell_h + layout.h(6.0) + ui.spacing().item_spacing.y,
                                    COLS,
                                    rows,
                                    display_ids.len(),
                                ) {
                                    if let Some(target_id) = display_ids.get(target_idx) {
                                        if *target_id != dragged {
                                            if let Some(pos) = display_ids.iter().position(|id| *id == dragged) {
                                                let mut new_filtered = display_ids.clone();
                                                new_filtered.remove(pos);
                                                new_filtered.insert(
                                                    target_idx.min(new_filtered.len()),
                                                    dragged.clone(),
                                                );
                                                let raw = settings.gauge_order.clone();
                                                settings.set_gauge_order(
                                                    Settings::rebuild_order(&raw, &new_filtered),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !*show_settings && resp.double_clicked() {
                    *expand_state = false;
                }
                if *show_settings && resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
                cells.push(((*spec).clone(), idx_global, cell_rect));
            }
        });
        if row_idx + 1 < rows {
            ui.add_space(layout.h(6.0));
        }
    }
    // Desired rects: preview only, no settings mutation while dragging.
    let state = read_drag_state(ui, "drag_gauge");
    let mut target_idx_opt: Option<usize> = None;
    if let (Some(_), Some(_), Some(_), Some(p)) =
        (&state.drag_id, state.drag_index, state.drag_grab_offset, state.pointer)
    {
        if let Some(origin_rect) = first_cell_rect {
            if !cells.is_empty() {
                target_idx_opt = gauge_target_from_pointer(
                    p,
                    origin_rect,
                    cell_w,
                    cell_h + layout.h(6.0) + ui.spacing().item_spacing.y,
                    COLS,
                    rows,
                    cells.len(),
                );
            }
        }
    }
    let preview_cells: Vec<(String, Rect)> = cells
        .iter()
        .map(|(spec, _, rect)| (spec.id.clone(), *rect))
        .collect();
    let (desired, placeholder_present, state) = compute_drag_preview(
        ui,
        &preview_cells,
        "drag_gauge",
        state,
        target_idx_opt,
        vec2(cell_w, cell_h),
    );
    let drag_id = state.drag_id;
    // Pass 2 (render): draw at eased rects.
    if !cells.is_empty() {
        let grid_bounds = Rect::from_min_max(cells.first().map(|c| c.2.min).unwrap(), cells.last().map(|c| c.2.max).unwrap());
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(grid_bounds).layout(Layout::top_down(Align::Min)),
            |ui| {
                let eased = ease_rects(ui, &desired, "gauge_anim");
                let eased_map: std::collections::HashMap<String, Rect> = eased.into_iter().collect();
                if drag_id.is_some() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                for (spec, _idx, _base_rect) in &cells {
                    if Some(&spec.id) == drag_id.as_ref() {
                        continue;
                    }
                    let Some(eased_rect) = eased_map.get(&spec.id).copied() else {
                        continue;
                    };
                    ui.allocate_new_ui(
                        egui::UiBuilder::new().max_rect(eased_rect).layout(Layout::top_down(Align::Center)),
                        |ui| draw_gauge(ui, spec, gauge_size, layout.u()),
                    );
                    if *show_settings {
                        ui.allocate_new_ui(
                            egui::UiBuilder::new().max_rect(eased_rect).layout(Layout::bottom_up(Align::Max)),
                            |ui| {
                                gauge_visibility_checkbox(ui, spec, settings, false);
                            },
                        );
                    }
                }
                if placeholder_present {
                    if let Some(rect) = eased_map.get("__placeholder__").copied() {
                        ui.painter().rect_filled(
                            rect,
                            egui::CornerRadius::ZERO,
                            Color32::from_rgba_unmultiplied(GREY.r(), GREY.g(), GREY.b(), 90),
                        );
                        ui.painter().rect_stroke(
                            rect,
                            egui::CornerRadius::ZERO,
                            Stroke::new(layout.f(1.0), GREY),
                            egui::StrokeKind::Middle,
                        );
                    }
                }
                if let Some(dragged_id) = &drag_id {
                    if let Some((spec, _idx, _base_rect)) =
                        cells.iter().find(|(s, _, _)| &s.id == dragged_id)
                    {
                        if let Some(eased_rect) = eased_map.get(dragged_id).copied() {
                            ui.painter().rect_filled(
                                eased_rect.translate(vec2(layout.w(4.0), layout.h(4.0))),
                                egui::CornerRadius::ZERO,
                                Color32::from_rgba_unmultiplied(0, 0, 0, 60),
                            );
                            ui.allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(eased_rect)
                                    .layout(Layout::top_down(Align::Center)),
                                |ui| draw_gauge(ui, spec, gauge_size, layout.u()),
                            );
                            if *show_settings {
                                ui.allocate_new_ui(
                                    egui::UiBuilder::new()
                                        .max_rect(eased_rect)
                                        .layout(Layout::bottom_up(Align::Max)),
                                    |ui| {
                                        gauge_visibility_checkbox(ui, spec, settings, true);
                                    },
                                );
                            }
                        }
                    }
                }
            },
        );
    }
    if *show_settings {
        ui.vertical_centered(|ui| { ui.label(RichText::new("(drag-drop to reorder)").size(layout.f(11.0)).color(Color32::from_rgb(245, 158, 11))); });
    }

    // ---- Detail rows ----
    ui.add_space(layout.h(8.0));

    if !*show_settings {
    for row in all_spark_descriptors(snap, gpus) {
        render_spark_row(ui, &row, history, settings, layout);
    }
    if snap.disks.is_empty() {
        ui.label(RichText::new("No disks").color(GREY));
    }
    if snap.nets.is_empty() {
        ui.label(RichText::new("No networks").color(GREY));
    }
    } else {
        show_sparkline_rows(ui, snap, gpus, history, settings, layout);
    }

    // ---- Footer ----
    ui.add_space(layout.h(8.0));
    ui.horizontal(|ui| {
        if settings.show_uptime || *show_settings {
            pill(ui, &format!("Up {}", format_uptime(snap.uptime_secs)), layout, if *show_settings { Some(&mut settings.show_uptime) } else { None });
        }
        ui.add_space(layout.h(8.0));
        if settings.show_processes || *show_settings {
            pill(ui, &format!("{} processes", snap.process_count), layout, if *show_settings { Some(&mut settings.show_processes) } else { None });
        }
        if settings.show_battery || *show_settings {
            if let Some(battery) = &snap.battery {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    battery_pill(ui, battery, layout, if *show_settings { Some(&mut settings.show_battery) } else { None });
                });
            }
        }
    });

    if *show_settings {
        ui.add_space(layout.h(4.0));
        ui.vertical_centered(|ui| { ui.label(RichText::new("(click to enable/disable)").size(layout.f(11.0)).color(Color32::from_rgb(245, 158, 11))); });
    }

    ui.cursor().top()
}

/// CPU/RAM/GPU/VRAM detail descriptors shared by the main column and
/// the sparkline rows. Disk/net rows are appended by `all_spark_descriptors`.
fn spark_descriptors<'a>(snap: &'a Snapshot, gpus: &[GpuInfo]) -> Vec<SparkRow<'a>> {
    let mut descriptors: Vec<SparkRow<'a>> = Vec::new();
    let cpu = &snap.cpu;
    descriptors.push(SparkRow::Detail {
        title: "CPU".to_string(),
        sub: format!("{} • {:.2} GHz • {} cores", cpu.model, cpu.freq_mhz / 1000.0, cpu.cores),
        right: format!("{:.0}%", cpu.pct),
        history_id: "cpu".to_string(),
        color: CPU_BASE,
    });
    let ram = &snap.ram;
    descriptors.push(SparkRow::Detail {
        title: "Memory".to_string(),
        sub: format!("{:.1} / {:.1} GB", ram.used_gb, ram.total_gb),
        right: format!("{:.0}%", ram.pct),
        history_id: "ram".to_string(),
        color: RAM_BASE,
    });
    for gpu in gpus {
        let mut metrics: Vec<String> = Vec::new();
        if let Some(temp) = gpu.temp_c {
            metrics.push(format!("{:.0}°", temp));
        }
        if let Some(rpm) = gpu.fan_rpm {
            metrics.push(format!("Fan {rpm} RPM"));
        } else if let Some(fan) = gpu.fan_pct {
            metrics.push(format!("Fan {:.0}%", fan));
        }
        if let Some(power) = gpu.power_w {
            metrics.push(format!("{:.0} W", power));
        }
        let base = format!("{} • {}", gpu.name, gpu.kind);
        let sub = if metrics.is_empty() {
            base
        } else {
            format!("{} • {}", metrics.join(" • "), base)
        };
        descriptors.push(SparkRow::Detail {
            title: format!("GPU {}", gpu.index),
            sub,
            right: format!("{:.0}%", gpu.pct),
            history_id: format!("gpu{}", gpu.index),
            color: GPU_BASES[gpu.index % GPU_BASES.len()],
        });
        // Shared predicate with the gauge path (main.rs build_specs):
        // has_vram_gauge() alone decides availability; missing
        // used/total/pct fall back to 0.0 rather than dropping the row.
        if gpu.has_vram_gauge() {
            descriptors.push(SparkRow::Detail {
                title: format!("GPU {} VRAM", gpu.index),
                sub: format!(
                    "{:.1} / {:.1} GB",
                    gpu.vram_used_gb.unwrap_or(0.0),
                    gpu.vram_total_gb.unwrap_or(0.0)
                ),
                right: format!("{:.0}%", gpu.vram_pct.unwrap_or(0.0)),
                history_id: format!("gpu{}_vram", gpu.index),
                color: RAM_BASE,
            });
        }
    }
    descriptors
}

/// Detail descriptors plus disk and net rows, in display order.
fn all_spark_descriptors<'a>(snap: &'a Snapshot, gpus: &[GpuInfo]) -> Vec<SparkRow<'a>> {
    let mut descriptors = spark_descriptors(snap, gpus);
    for disk in &snap.disks {
        descriptors.push(SparkRow::Disk(disk));
    }
    for net in &snap.nets {
        descriptors.push(SparkRow::Net(net));
    }
    descriptors
}

/// Render one sparkline descriptor (detail/disk/net) at the current flow
/// position, with settings-mode hidden checks handled by the row fns.
fn render_spark_row(
    ui: &mut Ui,
    row: &SparkRow<'_>,
    history: &History,
    settings: &Settings,
    layout: &mut AppLayout,
) {
    match row {
        SparkRow::Detail { title, sub, right, history_id, color } => {
            detail_row(ui, title, sub, right, history_id, *color, history, settings, layout);
        }
        SparkRow::Disk(disk) => {
            disk_row(ui, disk, history, settings, layout);
        }
        SparkRow::Net(net) => {
            net_row(ui, net, history, settings, layout);
        }
    }
}

fn show_sparkline_rows(
    ui: &mut Ui,
    snap: &Snapshot,
    gpus: &[GpuInfo],
    history: &History,
    settings: &mut Settings,
    layout: &mut AppLayout,
) {
    let mut descriptors: Vec<SparkRow<'_>> = all_spark_descriptors(snap, gpus);
    descriptors.retain(|d| !settings.is_sparkline_hidden(&d.id()));
    let ids: Vec<String> = descriptors.iter().map(|d| d.id()).collect();
    if settings.sparkline_order.is_empty() {
        settings.sparkline_order = settings.reorder_sparkline_ids(&ids);
    }
    let order = settings.reorder_sparkline_ids(&ids);
    let rows: Vec<SparkRow<'_>> = order
        .iter()
        .filter_map(|id| descriptors.iter().find(|d| &d.id() == id).cloned())
        .collect();
    if rows.is_empty() {
        return;
    }
    let avail_w = ui.available_width();
    let row_h = layout.h(46.0);
    // Pass 1 (flow reservation): reserve original slots; drag events are
    // handled immediately here, visuals render in pass 2.
    let mut cells: Vec<(SparkRow<'_>, usize, Rect)> = Vec::new();
    let mut first_cell_rect: Option<Rect> = None;
    for (idx, row) in rows.iter().enumerate() {
        let (cell_rect, resp) = ui.allocate_exact_size(vec2(avail_w, row_h), Sense::drag());
        if first_cell_rect.is_none() {
            first_cell_rect = Some(cell_rect);
        }
        if resp.drag_started() {
            record_drag_start(ui, "spark_drag", row.id(), idx, cell_rect);
        }
        if resp.drag_stopped() {
            if let Some(dragged) = take_dragged_id(ui, "spark_drag") {
                if !rows.is_empty() {
                    if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                        let origin_rect = first_cell_rect.unwrap_or(cell_rect);
                        let pitch = row_h + ui.spacing().item_spacing.y;
                        let raw = ((p.y - origin_rect.min.y) / pitch).floor();
                        if raw >= 0.0 && (raw as usize) < rows.len() {
                            let filtered_ids: Vec<String> = rows.iter().map(|r| r.id()).collect();
                            if let Some(pos) = filtered_ids.iter().position(|id| *id == dragged) {
                                let mut new_filtered = filtered_ids;
                                new_filtered.remove(pos);
                                new_filtered.insert(
                                    (raw as usize).min(new_filtered.len()),
                                    dragged.clone(),
                                );
                                let raw_order = settings.sparkline_order.clone();
                                settings.sparkline_order =
                                    Settings::rebuild_order(&raw_order, &new_filtered);
                            }
                        }
                    }
                }
            }
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        cells.push((row.clone(), idx, cell_rect));
    }
    // Desired rects: preview only, no settings mutation while dragging.
    let state = read_drag_state(ui, "spark_drag");
    let mut target_idx_opt: Option<usize> = None;
    if let (Some(_), Some(_), Some(_), Some(p)) =
        (&state.drag_id, state.drag_index, state.drag_grab_offset, state.pointer)
    {
        if let Some(origin_rect) = first_cell_rect {
            if !cells.is_empty() {
                let pitch = row_h + ui.spacing().item_spacing.y;
                let raw = ((p.y - origin_rect.min.y) / pitch).floor();
                if raw >= 0.0 && (raw as usize) < cells.len() {
                    target_idx_opt = Some(raw as usize);
                }
            }
        }
    }
    let preview_cells: Vec<(String, Rect)> = cells
        .iter()
        .map(|(row, _, rect)| (row.id(), *rect))
        .collect();
    let (desired, placeholder_present, state) = compute_drag_preview(
        ui,
        &preview_cells,
        "spark_drag",
        state,
        target_idx_opt,
        vec2(avail_w, row_h),
    );
    let drag_id = state.drag_id;
    // Pass 2 (render): draw at eased rects.
    if !cells.is_empty() {
        let grid_bounds = Rect::from_min_max(cells.first().map(|c| c.2.min).unwrap(), cells.last().map(|c| c.2.max).unwrap());
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(grid_bounds).layout(Layout::top_down(Align::Min)),
            |ui| {
                let eased = ease_rects(ui, &desired, "spark_anim");
                let eased_map: std::collections::HashMap<String, Rect> = eased.into_iter().collect();
                if drag_id.is_some() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                for (row, _idx, _base_rect) in &cells {
                    if Some(&row.id()) == drag_id.as_ref() {
                        continue;
                    }
                    let Some(eased_rect) = eased_map.get(&row.id()).copied() else {
                        continue;
                    };
                    ui.allocate_new_ui(
                        egui::UiBuilder::new().max_rect(eased_rect).layout(Layout::top_down(Align::Min)),
                        |ui| render_spark_row(ui, row, history, settings, layout),
                    );
                }
                if placeholder_present {
                    if let Some(r) = eased_map.get("__placeholder__").copied() {
                        ui.painter().rect_filled(
                            r,
                            egui::CornerRadius::ZERO,
                            Color32::from_rgba_unmultiplied(GREY.r(), GREY.g(), GREY.b(), 90),
                        );
                        ui.painter().rect_stroke(
                            r,
                            egui::CornerRadius::ZERO,
                            Stroke::new(layout.f(1.0), GREY),
                            egui::StrokeKind::Middle,
                        );
                    }
                }
                if let Some(dragged_id) = &drag_id {
                    if let Some((row, _idx, _base_rect)) =
                        cells.iter().find(|(r, _, _)| &r.id() == dragged_id)
                    {
                        if let Some(eased_rect) = eased_map.get(dragged_id).copied() {
                            ui.painter().rect_filled(
                                eased_rect.translate(vec2(layout.w(4.0), layout.h(4.0))),
                                egui::CornerRadius::ZERO,
                                Color32::from_rgba_unmultiplied(0, 0, 0, 60),
                            );
                            ui.allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(eased_rect)
                                    .layout(Layout::top_down(Align::Min)),
                                |ui| render_spark_row(ui, row, history, settings, layout),
                            );
                        }
                    }
                }
            },
        );
    }
}

fn show_settings_panel(
    ui: &mut Ui,
    snap: &Snapshot,
    gpus: &[GpuInfo],
    settings: &mut Settings,
    layout: &mut AppLayout,
    expand_state: &mut bool,
    mini_reorder: &mut bool,
    mini_reorder_order: &mut Vec<String>,
) -> f32 {
    // Hotkey capture: modifier-only presses produce no egui Key event, so
    // the first non-modifier key's `modifiers` snapshot carries the combo.
    if ui.data(|d| d.get_temp::<bool>(Id::new("hotkey_capture")).unwrap_or(false)) {
        let key_events: Vec<(egui::Key, bool, bool, egui::Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key { key, pressed, repeat, modifiers, .. } => {
                        Some((*key, *pressed, *repeat, *modifiers))
                    }
                    _ => None,
                })
                .collect()
        });
        for (key, pressed, repeat, modifiers) in key_events {
            if !pressed || repeat {
                continue;
            }
            if key == egui::Key::Escape {
                ui.data_mut(|d| {
                    d.remove::<bool>(Id::new("hotkey_capture"));
                });
                break;
            }
            // Require at least two modifiers plus the key.
            // Fewer modifiers: ignore the press and keep capturing.
            let modifier_count = modifiers.ctrl as usize
                + modifiers.alt as usize
                + modifiers.shift as usize
                + modifiers.mac_cmd as usize;
            if modifier_count < 2 {
                continue;
            }
            if let Some(combo) = crate::tray::format_combo(modifiers, &[key]) {
                settings.alternate_hotkey = combo;
                ui.data_mut(|d| {
                    d.remove::<bool>(Id::new("hotkey_capture"));
                });
                break;
            }
        }
    }
    ui.vertical_centered(|ui| { ui.heading(RichText::new("Settings").color(Color32::WHITE)); });
    ui.add_space(layout.h(8.0));
    ui.checkbox(&mut settings.autostart, RichText::new("Start on Windows login").color(Color32::WHITE));
    ui.checkbox(&mut settings.tray_icon, RichText::new("Tray icon").color(Color32::WHITE));
    ui.horizontal(|ui| {
        ui.checkbox(&mut settings.alternate_mode, RichText::new("Alternate mode").color(Color32::WHITE));
        let capturing = ui.data(|d| d.get_temp::<bool>(Id::new("hotkey_capture")).unwrap_or(false));
        let display = if capturing {
            "Input combo...".to_string()
        } else {
            settings.alternate_hotkey.clone()
        };
        let resp = ui.add(
            egui::Button::new(RichText::new(display).color(Color32::WHITE))
                .min_size(egui::vec2(layout.w(110.0), layout.h(18.0))),
        );
        if resp.clicked() && !capturing {
            ui.data_mut(|d| {
                d.insert_temp(Id::new("hotkey_capture"), true);
            });
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut settings.pixel_shifting, RichText::new("Pixel shifting (in sec)").color(Color32::WHITE));
        let mut buf = ui
            .data(|d| d.get_temp::<String>(Id::new("pixel_shift_interval_text")))
            .unwrap_or_else(|| settings.pixel_shift_interval_secs.to_string());
        let resp = ui.add_enabled(
            settings.pixel_shifting,
            egui::TextEdit::singleline(&mut buf).desired_width(layout.w(56.0)),
        );
        if resp.changed() {
            ui.data_mut(|d| {
                d.insert_temp(Id::new("pixel_shift_interval_text"), buf.clone());
            });
        }
        if resp.lost_focus() {
            if let Ok(v) = buf.trim().parse::<u32>() {
                // Clamp before writing the temp below, so the field does
                // not display the unclamped value until re-edited;
                // settings.normalize() later in this panel is a no-op
                // for this field.
                settings.pixel_shift_interval_secs = v.clamp(
                    *crate::config::PIXEL_SHIFT_INTERVAL_RANGE.start(),
                    *crate::config::PIXEL_SHIFT_INTERVAL_RANGE.end(),
                );
            }
            ui.data_mut(|d| {
                d.insert_temp(
                    Id::new("pixel_shift_interval_text"),
                    settings.pixel_shift_interval_secs.to_string(),
                );
            });
        }
    });
    divider(ui, layout);
    ui.scope(|ui| {
        ui.visuals_mut().override_text_color = Some(Color32::WHITE);
        ui.visuals_mut().widgets.inactive.fg_stroke.color = Color32::WHITE;
        ui.visuals_mut().widgets.hovered.fg_stroke.color = Color32::WHITE;
        ui.visuals_mut().widgets.active.fg_stroke.color = Color32::WHITE;
        ui.add(
            Slider::new(&mut settings.poll_interval_secs, crate::config::POLL_INTERVAL_RANGE)
                .step_by(0.1)
                .text(RichText::new("Poll interval (s)").color(Color32::WHITE)),
        );
        ui.add(
            Slider::new(&mut settings.mini_opacity, crate::config::MINI_OPACITY_RANGE)
                .text(RichText::new("Pinned opacity").color(Color32::WHITE)),
        );
        ui.add(
            Slider::new(&mut settings.warn_threshold, crate::config::WARN_THRESHOLD_RANGE)
                .text(RichText::new("Warn threshold (%)").color(Color32::WHITE)),
        );
        ui.add(
            Slider::new(&mut settings.crit_threshold, crate::config::CRIT_THRESHOLD_RANGE)
                .text(RichText::new("Crit threshold (%)").color(Color32::WHITE)),
        );
    });
    settings.normalize();
    divider(ui, layout);
    ui.label(RichText::new("Mini Gauges").strong().color(Color32::WHITE));
    let clicked = ui.vertical_centered(|ui| {
        ui.add(
            egui::Button::new(RichText::new("Re-order the mini gauges").color(Color32::WHITE))
                .min_size(egui::vec2(0.0, layout.h(28.0))),
        )
    }).inner.clicked();
    if clicked {
        *mini_reorder_order = settings.selected.clone();
        *mini_reorder = true;
        *expand_state = false;
    }
    divider(ui, layout);
    ui.label(RichText::new("Sparklines").strong().color(Color32::WHITE));
    ui.add_space(layout.h(4.0));
    settings_toggle_row(ui, settings, "cpu", "CPU", &format!("{:.0}%", snap.cpu.pct), layout);
    settings_toggle_row(ui, settings, "ram", "Memory", &format!("{:.0}%", snap.ram.pct), layout);
    for gpu in gpus {
        settings_toggle_row(ui, settings, &format!("gpu{}", gpu.index), &format!("GPU {}", gpu.index), &format!("{:.0}%", gpu.pct), layout);
        if gpu.has_vram_gauge() {
            settings_toggle_row(ui, settings, &format!("gpu{}_vram", gpu.index), &format!("GPU {} VRAM", gpu.index), &format!("{:.0}%", gpu.vram_pct.unwrap_or(0.0)), layout);
        }
    }
    for disk in &snap.disks {
        settings_toggle_row(ui, settings, &format!("disk:{}:io", disk.name), &trunc(&disk.name, 20), &format!("{:.0}%", disk.pct), layout);
    }
    for net in &snap.nets {
        settings_toggle_row(ui, settings, &format!("net:{}:io", net.name), &trunc(&net.name, 20), &format_bps(net.down_bps), layout);
    }
    ui.cursor().top()
}

fn divider(ui: &mut Ui, layout: &AppLayout) {
    let sep_rect = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover()).0;
    ui.painter().hline(
        egui::Rangef::new(sep_rect.left(), sep_rect.right()),
        sep_rect.center().y,
        Stroke::new(layout.f(1.0), Color32::from_rgba_unmultiplied(GREY.r(), GREY.g(), GREY.b(), 90)),
    );
}

fn settings_toggle_row(ui: &mut Ui, settings: &mut Settings, id: &str, title: &str, right: &str, layout: &AppLayout) {
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let mut visible = !settings.is_sparkline_hidden(id);
            if ui.checkbox(&mut visible, "").changed() {
                settings.set_sparkline_hidden(id, !visible);
            }
            ui.add_space(layout.h(4.0));
            ui.label(RichText::new(title).strong().color(Color32::WHITE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(right).color(Color32::WHITE));
            });
        });
    });
    divider(ui, layout);
}

pub(crate) fn ease_rects(
    ui: &mut Ui,
    desired: &[(String, Rect)],
    key: &str,
) -> Vec<(String, Rect)> {
    let now = ui.input(|i| i.time);
    let dt = match ui.data(|d| d.get_temp::<f64>(Id::new(format!("{key}_last_time")))) {
        Some(last) => (now - last).clamp(0.0, 0.1),
        None => 0.016,
    };
    let current: std::collections::HashMap<String, Rect> =
        ui.data(|d| d.get_temp(Id::new(key))).unwrap_or_default();
    let factor = (1.0 - (-14.0 * dt).exp()) as f32;
    let mut settled = true;
    let mut next: std::collections::HashMap<String, Rect> = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(desired.len());
    for (id, desired_rect) in desired {
        let cur = current.get(id).copied().unwrap_or(*desired_rect);
        let eased = cur.lerp_towards(desired_rect, factor);
        let eased = if (eased.min.x - desired_rect.min.x).abs() <= 0.5
            && (eased.min.y - desired_rect.min.y).abs() <= 0.5
            && (eased.max.x - desired_rect.max.x).abs() <= 0.5
            && (eased.max.y - desired_rect.max.y).abs() <= 0.5
        {
            *desired_rect
        } else {
            settled = false;
            eased
        };
        next.insert(id.clone(), eased);
        out.push((id.clone(), eased));
    }
    ui.data_mut(|d| {
        d.insert_temp(Id::new(key), next);
        d.insert_temp(Id::new(format!("{key}_last_time")), now);
    });
    if !settled {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
    out
}

fn pill_frame(layout: &AppLayout, highlighted: bool) -> Frame {
    let frame = Frame::NONE
        .fill(Color32::from_rgb(30, 36, 55))
        .corner_radius(999.0)
        .inner_margin(Margin::same((layout.f(6.0)).round() as i8));
    if highlighted {
        frame.stroke(Stroke::new(layout.f(1.5), Color32::from_rgb(46, 204, 113)))
    } else {
        frame
    }
}

fn pill_with(ui: &mut Ui, layout: &AppLayout, toggle: Option<&mut bool>, draw: impl FnOnce(&mut Ui)) {
    let highlighted = toggle.as_ref().is_some_and(|t| **t);
    let resp = pill_frame(layout, highlighted).show(ui, draw);
    if let Some(toggle) = toggle {
        if resp.response.interact(Sense::click()).clicked() {
            *toggle = !*toggle;
        }
    }
}

fn pill(ui: &mut Ui, text: &str, layout: &AppLayout, toggle: Option<&mut bool>) {
    pill_with(ui, layout, toggle, |ui| {
        ui.add(egui::Label::new(RichText::new(text).color(Color32::WHITE)).selectable(false));
    });
}

fn battery_pill(ui: &mut Ui, battery: &crate::metrics::BatteryInfo, layout: &AppLayout, toggle: Option<&mut bool>) {
    pill_with(ui, layout, toggle, |ui| {
        draw_battery_icon(ui, battery, layout);
    });
}

fn draw_battery_icon(ui: &mut Ui, battery: &crate::metrics::BatteryInfo, layout: &AppLayout) {
    let pct = battery.pct;
    let (blocks, color): (usize, Color32) = if pct >= 100.0 {
        (4, Color32::from_rgb(46, 204, 113))
    } else if pct >= 75.0 {
        (3, Color32::from_rgb(46, 204, 113))
    } else if pct >= 50.0 {
        (2, Color32::from_rgb(234, 179, 8))
    } else if pct >= 25.0 {
        (1, Color32::from_rgb(239, 68, 68))
    } else {
        (0, Color32::from_rgb(239, 68, 68))
    };
    let bolt_w = if battery.charging { layout.w(18.0) } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(layout.w(33.0) + bolt_w, layout.h(16.0)), Sense::hover());
    let painter = ui.painter();
    let body = Rect::from_min_size(rect.min, egui::vec2(layout.w(30.0), layout.h(14.0)));
    let nub = Rect::from_min_max(
        egui::pos2(body.right(), body.center().y - layout.h(3.0)),
        egui::pos2(body.right() + layout.w(3.0), body.center().y + layout.h(3.0)),
    );
    if pct < 25.0 {
        let on = (ui.ctx().input(|i| i.time) * 2.0) as i64 % 2 == 0;
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        if on {
            painter.rect_filled(body, layout.f(3.0), color);
        }
        painter.rect_stroke(body, layout.f(3.0), Stroke::new(layout.f(1.5), color), egui::StrokeKind::Middle);
        painter.rect_filled(nub, layout.f(1.0), color);
    } else {
        painter.rect_stroke(body, layout.f(3.0), Stroke::new(layout.f(1.5), color), egui::StrokeKind::Middle);
        painter.rect_filled(nub, layout.f(1.0), color);
        for i in 0..4 {
            let x = body.left() + layout.w(3.0) + i as f32 * layout.w(6.0);
            let slot = Rect::from_min_size(egui::pos2(x, body.center().y - layout.h(5.0)), egui::vec2(layout.w(4.5), layout.h(10.0)));
            let fill = if i < blocks {
                color
            } else {
                Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 45)
            };
            painter.rect_filled(slot, layout.f(1.0), fill);
        }
    }
    if battery.charging {
        let bx = rect.right() - layout.w(12.0);
        let by = rect.top();
        painter.add(egui::Shape::Path(egui::epaint::PathShape::convex_polygon(
            vec![
                egui::pos2(bx + layout.w(7.5), by),
                egui::pos2(bx + layout.w(1.5), by + layout.h(8.0)),
                egui::pos2(bx + layout.w(5.25), by + layout.h(8.0)),
                egui::pos2(bx + layout.w(3.75), by + layout.h(16.0)),
                egui::pos2(bx + layout.w(10.5), by + layout.h(7.0)),
                egui::pos2(bx + layout.w(6.75), by + layout.h(7.0)),
            ],
            Color32::from_rgb(46, 204, 113),
            Stroke::NONE,
        )));
    }
    resp.on_hover_ui(|ui| {
        ui.label(RichText::new(format!("{:.0}%", battery.pct)).color(Color32::WHITE));
    });
}

fn trunc(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}...", s.chars().take(max.saturating_sub(3)).collect::<String>())
    } else {
        s.to_string()
    }
}

fn fit_to_rows(ui: &Ui, text: &str, font_id: FontId, max_width: f32, max_rows: usize) -> String {
    // f32 is neither Hash nor Eq, so key on its bit pattern instead.
    type FitCache = std::collections::HashMap<(String, u32, u32, usize, String), String>;
    let family_key = match &font_id.family {
        FontFamily::Proportional => "proportional".to_string(),
        FontFamily::Monospace => "monospace".to_string(),
        FontFamily::Name(name) => format!("name:{name}"),
    };
    let key = (
        text.to_string(),
        font_id.size.to_bits(),
        max_width.to_bits(),
        max_rows,
        family_key,
    );
    if let Some(hit) = ui.data(|d| d.get_temp::<FitCache>(Id::new("fit_to_rows_cache")).and_then(|c| c.get(&key).cloned())) {
        return hit;
    }
    let fits = |s: &str| {
        ui.fonts(|f| f.layout(s.to_string(), font_id.clone(), Color32::WHITE, max_width).rows.len()) <= max_rows
    };
    let result = if fits(text) {
        text.to_string()
    } else {
        let chars: Vec<char> = text.chars().collect();
        let mut lo = 0usize;
        let mut hi = chars.len();
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let cand: String = chars[..mid].iter().collect::<String>() + "...";
            if fits(&cand) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let mut out: String = chars[..lo].iter().collect();
        out.push_str("...");
        out
    };
    ui.data_mut(|d| {
        let mut cache = d.get_temp::<FitCache>(Id::new("fit_to_rows_cache")).unwrap_or_default();
        if cache.len() >= 512 { cache.clear(); }
        cache.insert(key, result.clone());
        d.insert_temp(Id::new("fit_to_rows_cache"), cache);
    });
    result
}

fn text_block(ui: &mut Ui, title: &str, sub: &str, text_w: f32, layout: &AppLayout) {
    let title_font = FontId::new(layout.f(12.5), FontFamily::Monospace);
    let sub_font = FontId::new(layout.f(11.0), FontFamily::Monospace);
    let line_h = |font: &FontId| {
        ui.fonts(|fonts| fonts.layout("M".to_string(), font.clone(), Color32::WHITE, f32::INFINITY).size().y)
    };
    let title_h = line_h(&title_font);
    let sub_h = line_h(&sub_font);
    let (rect, _) = ui.allocate_exact_size(vec2(text_w, title_h + 2.0 * sub_h), Sense::hover());
    let painter = ui.painter();
    painter.text(rect.min, Align2::LEFT_TOP, title, title_font.clone(), Color32::WHITE);
    let galley = ui.fonts(|fonts| fonts.layout(sub.to_string(), sub_font, Color32::WHITE, text_w));
    painter.galley(rect.min + vec2(0.0, title_h), galley, Color32::WHITE);
}

fn fmt_mb_per_sec(bps: f64) -> String {
    format!("{:.1} MB/s", bps / 1024.0 / 1024.0)
}

fn sparkline_row_tail(
    ui: &mut Ui,
    text_w: f32,
    title: &str,
    sub: &str,
    right: String,
    layout: &AppLayout,
    draw_sparkline: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        draw_sparkline(ui);
        ui.add_space(layout.w(10.0));
        text_block(ui, title, sub, text_w, layout);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(right);
        });
    });
    divider(ui, layout);
}

/// Shared sparkline row: hidden check, spark/text layout, fitted
/// title/sub, and `sparkline_row_tail` with the given series and hover.
/// `render_spark_row` dispatches Detail/Disk/Net to the thin wrappers
/// below, which only build these parameters.
fn spark_row(
    ui: &mut Ui,
    hidden_id: &str,
    title: &str,
    sub: &str,
    right: String,
    right_w: f32,
    series: &[(&std::collections::VecDeque<f32>, Color32, bool)],
    hover: Option<&str>,
    settings: &Settings,
    layout: &mut AppLayout,
) {
    if settings.is_sparkline_hidden(hidden_id) {
        return;
    }
    let avail = ui.available_rect_before_wrap();
    let spark_w = layout.w(135.0);
    let text_w = (avail.width() - spark_w - layout.w(10.0) - layout.w(right_w)).max(layout.w(60.0));
    let title = fit_to_rows(ui, title, FontId::new(layout.f(12.5), FontFamily::Monospace), text_w, 1);
    let sub = fit_to_rows(ui, sub, FontId::new(layout.f(11.0), FontFamily::Monospace), text_w, 2);
    sparkline_row_tail(ui, text_w, &title, &sub, right, layout, |ui| {
        let resp = draw_sparkline_multi(ui, series, spark_w, layout.h(45.0), layout.u());
        if let Some(hover) = hover {
            resp.on_hover_ui(|ui| {
                ui.label(RichText::new(hover).color(Color32::WHITE));
            });
        }
    });
}

fn disk_row(
    ui: &mut Ui,
    disk: &crate::metrics::DiskInfo,
    history: &History,
    settings: &Settings,
    layout: &mut AppLayout,
) {
    let series = [
        (history.get(&format!("disk:{}:rd", disk.name)), DUAL_LEFT_COLOR, false),
        (history.get(&format!("disk:{}:wr", disk.name)), DUAL_RIGHT_COLOR, true),
    ];
    spark_row(
        ui,
        &format!("disk:{}:io", disk.name),
        &disk.name,
        &format!("{} • {:.1}/{:.1} GB • rd {} wr {}", disk.mount, disk.used_gb, disk.total_gb, format_bps(disk.read_bps), format_bps(disk.write_bps)),
        format!("R: {}\nW: {}", fmt_mb_per_sec(disk.read_bps), fmt_mb_per_sec(disk.write_bps)),
        112.0,
        &series,
        Some("Blue: Read | Orange: Write"),
        settings,
        layout,
    );
}

fn net_row(
    ui: &mut Ui,
    net: &NetInfo,
    history: &History,
    settings: &Settings,
    layout: &mut AppLayout,
) {
    let series = [
        (history.get(&format!("net:{}:dn", net.name)), DUAL_LEFT_COLOR, false),
        (history.get(&format!("net:{}:up", net.name)), DUAL_RIGHT_COLOR, true),
    ];
    spark_row(
        ui,
        &format!("net:{}:io", net.name),
        &net.name,
        &format!("up {} dn {}", format_bps(net.up_bps), format_bps(net.down_bps)),
        format!("D: {}\nU: {}", fmt_mb_per_sec(net.down_bps), fmt_mb_per_sec(net.up_bps)),
        112.0,
        &series,
        Some("Blue: Download | Orange: Upload"),
        settings,
        layout,
    );
}

fn detail_row(
    ui: &mut Ui,
    title: &str,
    sub: &str,
    right: &str,
    history_id: &str,
    color: Color32,
    history: &History,
    settings: &Settings,
    layout: &mut AppLayout,
) {
    let series = [(history.get(history_id), color, false)];
    spark_row(
        ui,
        history_id,
        title,
        sub,
        right.to_string(),
        56.0,
        &series,
        None,
        settings,
        layout,
    );
}
