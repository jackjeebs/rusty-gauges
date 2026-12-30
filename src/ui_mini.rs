use crate::layout::{GREY, Layout};
use crate::ui_gauges::{draw_gauge, GaugeSpec};
use egui::{pos2, Align, Color32, Id, Layout as EguiLayout, Rect, Sense, Ui, ViewportCommand};

pub enum MiniAction {
    None,
    ApplyAndSave,
}

/// Specs for `ids` in order, deduplicated by spec id. Shared by the
/// normal mini draw and show_reorder.
fn filtered_specs<'a>(ids: &[String], specs: &'a [GaugeSpec]) -> Vec<&'a GaugeSpec> {
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    ids.iter()
        .filter_map(|id| specs.iter().find(|s| &s.id == id))
        .filter(|spec| seen.insert(spec.id.as_str()))
        .collect()
}

pub fn show(
    ui: &mut Ui,
    specs: &[GaugeSpec],
    selected_ids: &[String],
    mini_opacity: f32,
    expand: &mut bool,
    locked: &mut bool,
    pending_click_through: &mut Option<bool>,
    layout: &mut Layout,
    reorder: bool,
    reorder_order: &mut Vec<String>,
) -> (MiniAction, usize) {
    let ctx = ui.ctx().clone();

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgba_premultiplied(
            14,
            18,
            32,
            (255.0 * mini_opacity) as u8,
        ),
    );

    let gauges_rect = Rect::from_min_max(
        rect.min + egui::vec2(layout.w(crate::layout::MINI_LEFT_PAD), layout.h(4.0)),
        egui::pos2(rect.right() - layout.w(crate::layout::MINI_RIGHT_PAD), rect.top() + layout.h(crate::layout::MINI_GAUGES_H)),
    );

    let response = ui.interact(
        gauges_rect,
        Id::new("mini_gauges"),
        if reorder { Sense::hover() } else { Sense::click_and_drag() },
    );
    let pin_rect = Rect::from_min_max(
        egui::pos2(rect.right() - layout.w(28.0), rect.top() + layout.h(18.0)),
        egui::pos2(rect.right(), rect.top() + layout.h(46.0)),
    );
    let pin_disabled = reorder;
    if !*locked && !pin_disabled {
        let pin_resp = ui.interact(pin_rect, Id::new("mini_pin"), Sense::click());
        let pin_resp = pin_resp.on_hover_text("Right-click to pin the window");
        if pin_resp.secondary_clicked() {
            *locked = true;
            *pending_click_through = Some(true);
        }
    }
    if !*locked && !reorder {
        if response.drag_started() {
            ui.data_mut(|d| d.insert_temp(Id::new("window_drag_active"), true));
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if response.drag_stopped() {
            ui.data_mut(|d| d.insert_temp(Id::new("window_drag_active"), false));
        }
        if response.double_clicked() {
            *expand = true;
        }
    }

    if reorder {
        let (action, visible_count) = show_reorder(ui, specs, reorder_order, layout, gauges_rect, rect);
        let pin_center = pin_rect.center();
        crate::ui_gauges::draw_pin(ui, pin_center, *locked, pin_disabled, layout.u());
        crate::layout::corner_handles(ui, rect, layout, false, visible_count, *locked, false, reorder);
        return (action, visible_count);
    } else {
        let filtered = filtered_specs(selected_ids, specs);
        let filtered_len = filtered.len();
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(gauges_rect)
                .layout(EguiLayout::left_to_right(Align::TOP)),
            |ui| {
                if filtered.is_empty() {
                    ui.label("No gauges selected — double-click to expand");
                } else {
                    ui.horizontal(|ui| {
                        for spec in filtered {
                            draw_gauge(ui, spec, layout.f(crate::layout::MINI_GAUGE_SIZE), layout.u());
                        }
                    });
                }
            },
        );

        let pin_center = pin_rect.center();
        crate::ui_gauges::draw_pin(ui, pin_center, *locked, pin_disabled, layout.u());
        crate::layout::corner_handles(ui, rect, layout, false, filtered_len, *locked, false, reorder);
        return (MiniAction::None, filtered_len);
    }
}

fn show_reorder(
    ui: &mut Ui,
    specs: &[GaugeSpec],
    reorder_order: &mut Vec<String>,
    layout: &mut Layout,
    gauges_rect: Rect,
    rect: Rect,
) -> (MiniAction, usize) {
    let filtered = filtered_specs(reorder_order, specs);
    let visible_count = filtered.len();
    if filtered.is_empty() {
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(gauges_rect)
                .layout(EguiLayout::left_to_right(Align::TOP)),
            |ui| {
                ui.label("No gauges selected");
            },
        );
    } else {
        let cell_w = layout.f(crate::layout::MINI_GAUGE_SIZE);
        let cell_h = layout.f(crate::layout::MINI_GAUGE_SIZE + 16.0);
        // Match mini_w's reserved (n-1)*8*u gap: cells pitch at cell_w + gap.
        let pitch = cell_w + layout.f(crate::layout::MINI_GAUGE_GAP);
        // Pass 1 (flow reservation): reserve original slots; drag events
        // are handled immediately here, visuals render in pass 2.
        let mut cells: Vec<(GaugeSpec, usize, Rect)> = Vec::new();
        let mut first_cell_rect: Option<Rect> = None;
        // Constrain pass 1 to gauges_rect (MINI_LEFT_PAD / h(4.0) offset),
        // matching the normal/empty branches, so cells do not start at
        // the window's left/top edge.
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(gauges_rect)
                .layout(EguiLayout::left_to_right(Align::TOP)),
            |ui| {
            ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = layout.f(crate::layout::MINI_GAUGE_GAP);
            for (idx, spec) in filtered.iter().enumerate() {
                let (cell_rect, resp) = ui.allocate_exact_size(
                    egui::vec2(cell_w, cell_h),
                    Sense::drag(),
                );
                if first_cell_rect.is_none() {
                    first_cell_rect = Some(cell_rect);
                }
                if resp.drag_started() {
                    crate::ui_expanded::record_drag_start(ui, "mini_reorder_drag", spec.id.clone(), idx, cell_rect);
                }
                if resp.drag_stopped() {
                    if let Some(dragged) = crate::ui_expanded::take_dragged_id(ui, "mini_reorder_drag") {
                        if !filtered.is_empty() {
                            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                                let origin_rect = first_cell_rect.unwrap_or(cell_rect);
                                if p.y >= origin_rect.min.y && p.y < origin_rect.max.y {
                                    let raw = ((p.x - origin_rect.min.x) / pitch).floor();
                                    if raw >= 0.0 && (raw as usize) < filtered.len() {
                                        let target_idx = raw as usize;
                                        let filtered_ids: Vec<String> =
                                            filtered.iter().map(|s| s.id.clone()).collect();
                                        if let Some(pos) =
                                            filtered_ids.iter().position(|id| *id == dragged)
                                        {
                                            let mut new_filtered = filtered_ids;
                                            new_filtered.remove(pos);
                                            new_filtered.insert(
                                                target_idx.min(new_filtered.len()),
                                                dragged,
                                            );
                                            let raw_order = reorder_order.clone();
                                            *reorder_order =
                                                crate::config::Settings::rebuild_order(
                                                    &raw_order,
                                                    &new_filtered,
                                                );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
                cells.push(((*spec).clone(), idx, cell_rect));
            }
            });
            },
        );

        // Desired rects: preview only, no settings mutation while dragging.
        let state = crate::ui_expanded::read_drag_state(ui, "mini_reorder_drag");
        let mut target_idx_opt: Option<usize> = None;
        if let (Some(_), Some(_), Some(_), Some(p)) =
            (&state.drag_id, state.drag_index, state.drag_grab_offset, state.pointer)
        {
            if let Some(origin_rect) = first_cell_rect {
                if !cells.is_empty() && p.y >= origin_rect.min.y && p.y < origin_rect.max.y {
                    let raw = ((p.x - origin_rect.min.x) / pitch).floor();
                    if raw >= 0.0 && (raw as usize) < cells.len() {
                        target_idx_opt = Some(raw as usize);
                    }
                }
            }
        }
        let preview_cells: Vec<(String, Rect)> = cells
            .iter()
            .map(|(spec, _, rect)| (spec.id.clone(), *rect))
            .collect();
        let (desired, placeholder_present, state) = crate::ui_expanded::compute_drag_preview(
            ui,
            &preview_cells,
            "mini_reorder_drag",
            state,
            target_idx_opt,
            egui::vec2(cell_w, cell_h),
        );
        let drag_id = state.drag_id;
        // Pass 2 (render): draw at eased rects.
        if !cells.is_empty() {
            let grid_bounds = Rect::from_min_max(cells.first().map(|c| c.2.min).unwrap(), cells.last().map(|c| c.2.max).unwrap());
            ui.allocate_new_ui(
                egui::UiBuilder::new().max_rect(grid_bounds).layout(EguiLayout::top_down(Align::Min)),
                |ui| {
                    let eased = crate::ui_expanded::ease_rects(ui, &desired, "mini_reorder_anim");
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
                            egui::UiBuilder::new().max_rect(eased_rect).layout(EguiLayout::top_down(Align::Center)),
                            |ui| draw_gauge(ui, spec, layout.f(crate::layout::MINI_GAUGE_SIZE), layout.u()),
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
                                egui::Stroke::new(layout.f(1.0), GREY),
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
                                    eased_rect.translate(egui::vec2(layout.w(4.0), layout.h(4.0))),
                                    egui::CornerRadius::ZERO,
                                    Color32::from_rgba_unmultiplied(0, 0, 0, 60),
                                );
                                ui.allocate_new_ui(
                                    egui::UiBuilder::new()
                                        .max_rect(eased_rect)
                                        .layout(EguiLayout::top_down(Align::Center)),
                                    |ui| draw_gauge(ui, spec, layout.f(crate::layout::MINI_GAUGE_SIZE), layout.u()),
                                );
                            }
                        }
                    }
                },
            );
        }
    }
    // Apply and Save button, below the gauges.
    let btn_rect = Rect::from_min_max(
        pos2(rect.left(), rect.top() + layout.h(crate::layout::MINI_REORDER_BTN_TOP)),
        pos2(rect.right(), rect.top() + layout.h(crate::layout::MINI_REORDER_BTN_TOP) + layout.h(28.0)),
    );
    let mut apply = false;
    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(btn_rect).layout(EguiLayout::top_down(Align::Center)),
        |ui| {
            if ui
                .add(
                    egui::Button::new("Apply and Save")
                        .min_size(egui::vec2(0.0, layout.h(28.0))),
                )
                .clicked()
            {
                apply = true;
            }
        },
    );
    if apply {
        (MiniAction::ApplyAndSave, visible_count)
    } else {
        (MiniAction::None, visible_count)
    }
}
