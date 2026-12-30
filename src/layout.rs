use egui::{Color32, Id, Sense, ViewportCommand};

pub struct Layout {
    pub sx: f32,
    pub sy: f32,
    pub zoom: f32,
}

pub const REF_W: f32 = 1920.0;
pub const REF_H: f32 = 1080.0;
pub const REF_EXPANDED_W: f32 = 342.0;
pub const REF_EXPANDED_H: f32 = 560.0;
pub const REF_MINI_H: f32 = 88.0;
pub const REF_SETTINGS_W: f32 = 308.0;
pub const MINI_LEFT_PAD: f32 = 4.0;
pub const MINI_RIGHT_PAD: f32 = 34.0;
pub const MINI_GAUGE_SIZE: f32 = 56.0;
pub const MINI_GAUGE_GAP: f32 = 8.0;
pub const MINI_MIN_W: f32 = 120.0;
pub const MINI_GAUGES_H: f32 = 76.0;
pub const MINI_REORDER_BTN_TOP: f32 = 84.0;
pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 3.0;
// Super-sampling factor: egui zoom_factor is set to this once, and every
// Layout measure is divided by it, so ViewportCommand::InnerSize (points *
// zoom_factor * scale_factor) yields exactly the old physical window size
// while egui renders at 1.5x point density.
pub const SUPER_SAMPLE: f32 = 1.5;
pub const GREY: Color32 = Color32::from_rgb(150, 160, 180);

impl Layout {
    pub fn fallback() -> Self {
        Self {
            sx: 1.0,
            sy: 1.0,
            zoom: 1.0,
        }
    }

    // monitor_size is in egui POINTS (physical / native_pixels_per_point). Recover physical pixels.
    pub fn from_monitor(
        monitor_size: Option<egui::Vec2>,
        native_ppp: Option<f32>,
        keep_zoom: f32,
    ) -> Self {
        let phys = match monitor_size {
            Some(m) if m.x > 0.0 && m.y > 0.0 => m * native_ppp.unwrap_or(1.0).max(0.1),
            _ => egui::vec2(REF_W, REF_H),
        };
        Self {
            sx: (phys.x / REF_W).clamp(0.25, 4.0),
            sy: (phys.y / REF_H).clamp(0.25, 4.0),
            zoom: keep_zoom.clamp(ZOOM_MIN, ZOOM_MAX),
        }
    }

    pub fn u(&self) -> f32 {
        self.sx.min(self.sy) * self.zoom / SUPER_SAMPLE
    } // isotropic unit
    pub fn w(&self, v: f32) -> f32 {
        v * self.sx * self.zoom / SUPER_SAMPLE
    } // horizontal measures
    pub fn h(&self, v: f32) -> f32 {
        v * self.sy * self.zoom / SUPER_SAMPLE
    } // vertical measures
    pub fn f(&self, v: f32) -> f32 {
        v * self.u()
    } // fonts, strokes, radii, paddings
    pub fn expanded_w(&self) -> f32 {
        self.w(REF_EXPANDED_W)
    }
    pub fn settings_w(&self) -> f32 {
        self.w(REF_SETTINGS_W)
    }
    pub fn expanded_h_ref(&self) -> f32 {
        self.h(REF_EXPANDED_H)
    }
    pub fn mini_h(&self) -> f32 {
        self.h(REF_MINI_H)
    }
    pub fn mini_reorder_h(&self) -> f32 {
        // Button top (MINI_REORDER_BTN_TOP) + 28.0 button height
        // (ui_mini btn_rect) + 12.0 bottom margin = 124.0.
        self.h(MINI_REORDER_BTN_TOP + 28.0 + 12.0)
    }
    pub fn mini_w(&self, n: usize) -> f32 {
        let n = n.max(1) as f32;
        (self.w(MINI_LEFT_PAD) + self.w(MINI_RIGHT_PAD) + n * self.f(MINI_GAUGE_SIZE)
            + (n - 1.0) * MINI_GAUGE_GAP * self.u())
            .max(self.w(MINI_MIN_W))
    }

    // Scale egui Style from its KNOWN defaults (do not read current style — avoid compounding).
    pub fn apply_style(&self, ctx: &egui::Context) {
        let u = self.u().max(0.25);
        let mut style = egui::Style::default();
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(9.0 * u, egui::FontFamily::Monospace),
        );
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(12.5 * u, egui::FontFamily::Monospace),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(12.5 * u, egui::FontFamily::Monospace),
        );
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(18.0 * u, egui::FontFamily::Monospace),
        );
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            egui::FontId::new(12.0 * u, egui::FontFamily::Monospace),
        );
        style.spacing.item_spacing = egui::vec2(8.0 * u, 3.0 * u);
        style.spacing.window_margin = egui::Margin::same((6.0 * u).round() as i8);
        style.spacing.button_padding = egui::vec2(4.0 * u, 1.0 * u);
        style.spacing.indent = 18.0 * u;
        style.spacing.interact_size = egui::vec2(40.0 * u, 18.0 * u);
        style.spacing.slider_width = 100.0 * u;
        style.spacing.slider_rail_height = 8.0 * u;
        style.spacing.combo_width = 100.0 * u;
        style.spacing.icon_width = 14.0 * u;
        style.spacing.icon_width_inner = 8.0 * u;
        style.spacing.icon_spacing = 4.0 * u;
        let mut visuals = egui::Visuals::dark();
        visuals.override_text_color = Some(Color32::from_rgb(255, 255, 255));
        for w in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
        ] {
            w.fg_stroke.color = Color32::WHITE;
            w.bg_fill = Color32::from_rgb(30, 36, 56);
            w.weak_bg_fill = Color32::from_rgb(30, 36, 56);
        }
        visuals.extreme_bg_color = Color32::from_rgb(30, 36, 56);
        style.visuals = visuals;
        ctx.set_style_of(egui::Theme::Dark, style.clone());
        ctx.set_style_of(egui::Theme::Light, style);
    }
}

pub fn corner_handles(ui: &mut egui::Ui, win: egui::Rect, layout: &mut Layout, expanded: bool, selected_n: usize, locked: bool, settings_open: bool, mini_reorder: bool) {
    let s = layout.f(12.0);
    let handles: [(&str, egui::Rect, bool); 2] = [
        ("corner_handle_left", egui::Rect::from_min_max(egui::pos2(win.min.x, win.max.y - s), egui::pos2(win.min.x + s, win.max.y)), true),
        ("corner_handle_right", egui::Rect::from_min_max(egui::pos2(win.max.x - s, win.max.y - s), win.max), false),
    ];
    let sense = if locked { Sense::hover() } else { Sense::drag() };
    let (inner_rect, native_pixels_per_point) = ui.ctx().input(|i| {
        let v = i.viewport();
        (v.inner_rect, v.native_pixels_per_point)
    });
    for (id, rect, is_left) in handles {
        let resp = ui.interact(rect, Id::new(id), sense);
        if resp.drag_started() {
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                let start_width = if expanded { layout.expanded_w() + if settings_open { layout.settings_w() } else { 0.0 } } else { layout.mini_w(selected_n) };
                let start_height = inner_rect.map(|r| r.height())
                    .unwrap_or_else(|| if expanded { layout.expanded_h_ref() } else if mini_reorder { layout.mini_reorder_h() } else { layout.mini_h() });
                ui.data_mut(|d| {
                    d.insert_temp(Id::new("resize_origin"), p);
                    d.insert_temp(Id::new("resize_start_width"), start_width);
                    d.insert_temp(Id::new("resize_start_height"), start_height);
                    d.insert_temp(Id::new("resize_start_zoom"), layout.zoom);
                });
            }
        }
        if resp.dragged() {
            let origin = ui.data(|d| d.get_temp::<egui::Pos2>(Id::new("resize_origin")));
            let start_width = ui.data(|d| d.get_temp::<f32>(Id::new("resize_start_width")));
            let start_height = ui.data(|d| d.get_temp::<f32>(Id::new("resize_start_height")));
            let start_zoom = ui.data(|d| d.get_temp::<f32>(Id::new("resize_start_zoom")));
            let p = ui.input(|i| i.pointer.latest_pos());
            if let (Some(origin), Some(start_width), Some(start_height), Some(start_zoom), Some(p)) =
                (origin, start_width, start_height, start_zoom, p)
            {
                let at_edge = match (Some(p), inner_rect) {
                    (Some(p), Some(inner)) => {
                        let ppp = native_pixels_per_point.unwrap_or(1.0);
                        match crate::overlay::virtual_screen_bounds() {
                            Some((min_x, min_y, sw, sh)) => {
                                let sx_px = (inner.min.x + p.x) * ppp;
                                let sy_px = (inner.min.y + p.y) * ppp;
                                sx_px <= min_x as f32 + 12.0
                                    || sx_px >= (min_x + sw) as f32 - 12.0
                                    || sy_px <= min_y as f32 + 12.0
                                    || sy_px >= (min_y + sh) as f32 - 12.0
                            }
                            None => false,
                        }
                    }
                    _ => true, // pointer unavailable: kill rather than drag on stale data
                };
                if at_edge {
                    if expanded && layout.zoom != start_zoom {
                        ui.data_mut(|d| d.insert_temp(Id::new("corner_zoom_changed"), true));
                    }
                    layout.zoom = start_zoom;
                    layout.apply_style(ui.ctx());
                    crate::overlay::set_layout_scale(layout.sx, layout.sy, layout.zoom,
                        native_pixels_per_point.unwrap_or(1.0));
                    ui.ctx().send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(start_width, start_height)));
                    ui.data_mut(|d| {
                        d.remove::<egui::Pos2>(Id::new("resize_origin"));
                        d.remove::<f32>(Id::new("resize_start_width"));
                        d.remove::<f32>(Id::new("resize_start_height"));
                        d.remove::<f32>(Id::new("resize_start_zoom"));
                    });
                    // skip the normal delta handling below
                } else if start_width > 0.0 && start_height > 0.0 {
                    let dx = if is_left { origin.x - p.x } else { p.x - origin.x };
                    let dy = p.y - origin.y;
                    let dy_width = dy * (start_width / start_height);
                    let width_delta = if dx.abs() >= dy_width.abs() { dx } else { dy_width };
                    let new_zoom = (start_zoom * (start_width + width_delta) / start_width).clamp(ZOOM_MIN, ZOOM_MAX);
                    if new_zoom != layout.zoom {
                        if expanded {
                            ui.data_mut(|d| d.insert_temp(Id::new("corner_zoom_changed"), true));
                        }
                        layout.zoom = new_zoom;
                        crate::overlay::set_layout_scale(layout.sx, layout.sy, layout.zoom,
                            native_pixels_per_point.unwrap_or(1.0));
                        layout.apply_style(ui.ctx());
                        let size = if expanded {
                            egui::vec2(layout.expanded_w() + if settings_open { layout.settings_w() } else { 0.0 }, start_height * (new_zoom / start_zoom))
                        } else {
                            egui::vec2(layout.mini_w(selected_n), if mini_reorder { layout.mini_reorder_h() } else { layout.mini_h() })
                        };
                        ui.ctx().send_viewport_cmd(ViewportCommand::InnerSize(size));
                    }
                }
            }
        }
        if resp.drag_stopped() {
            ui.data_mut(|d| {
                d.remove::<egui::Pos2>(Id::new("resize_origin"));
                d.remove::<f32>(Id::new("resize_start_width"));
                d.remove::<f32>(Id::new("resize_start_height"));
                d.remove::<f32>(Id::new("resize_start_zoom"));
            });
        }
    }
    // Squares are drawn in the frame/margin area, outside the CentralPanel clip rect:
    // expand the clip to the full window rect, draw, then restore.
    if !locked {
        let old_clip = ui.clip_rect();
        ui.set_clip_rect(win);
        for (_, rect, _) in handles {
            ui.painter().rect_filled(rect, egui::CornerRadius::ZERO, Color32::from_rgb(30, 36, 56));
        }
        ui.set_clip_rect(old_clip);
    }
}
