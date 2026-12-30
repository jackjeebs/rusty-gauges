use crate::layout::GREY;
use egui::{Align2, Color32, FontId, FontFamily, Painter, Pos2, Rect, Sense, Stroke, vec2};
use std::collections::VecDeque;
use std::f32::consts::PI;

pub const DUAL_LEFT_COLOR: Color32 = Color32::from_rgb(20, 184, 166);
pub const DUAL_RIGHT_COLOR: Color32 = Color32::from_rgb(249, 115, 22);
pub const CPU_BASE: Color32 = Color32::from_rgb(249, 115, 22);
pub const RAM_BASE: Color32 = Color32::from_rgb(59, 130, 246);
pub const TEMP_COLOR: Color32 = Color32::from_rgb(239, 68, 68);
pub const GREEN: Color32 = Color32::from_rgb(46, 204, 113);

pub const GPU_BASES: [Color32; 3] = [
    Color32::from_rgb(168, 85, 247),
    Color32::from_rgb(20, 184, 166),
    Color32::from_rgb(236, 72, 153),
];

#[derive(Clone, Debug)]
pub struct DualValues {
    pub left_pct: f32, pub right_pct: f32,
    pub left_color: Color32, pub right_color: Color32,
}

#[derive(Clone, Debug)]
pub struct GaugeSpec {
    pub id: String,
    pub label: String,
    pub pct: f32,
    pub display: String,
    pub color: egui::Color32,
    pub dual: Option<DualValues>,
}

pub fn gauge_color(pct: f32, warn: f32, crit: f32, base: egui::Color32) -> egui::Color32 {
    if pct >= crit {
        Color32::from_rgb(239, 68, 68)
    } else if pct >= warn {
        Color32::from_rgb(245, 158, 11)
    } else {
        base
    }
}

fn arc_points(center: Pos2, radius: f32, start: f32, sweep: f32, pixels_per_point: f32) -> Vec<Pos2> {
    let steps = ((radius * pixels_per_point * 1.5).round() as usize).clamp(48, 128);
    (0..=steps)
        .map(|i| {
            let angle = start + sweep * (i as f32 / steps as f32);
            Pos2::new(center.x + radius * angle.cos(), center.y + radius * angle.sin())
        })
        .collect()
}

pub fn draw_gauge(ui: &mut egui::Ui, spec: &GaugeSpec, size: f32, u: f32) {
    let rect = ui.allocate_exact_size(vec2(size, size + 16.0 * u), Sense::hover()).0;
    let painter = ui.painter();

    let ring_center = Pos2::new(rect.center().x, rect.top() + size * 0.5);
    let radius = (size * 0.5 - 4.0 * u).max(4.0 * u);

    let start_angle = PI * 0.75; // 135 degrees: arc runs 135 -> 180(left) -> 270(top) -> 360(right) -> 45, leaving 90-degree gap centred at bottom (90 deg)
    let full_sweep = PI * 1.5;    // 270 degrees

    // Background ring (grey).
    painter.line(
        arc_points(ring_center, radius, start_angle, full_sweep, ui.ctx().pixels_per_point()),
        Stroke::new(6.0 * u, Color32::from_rgb(55, 60, 80)),
    );
    if let Some(dual) = &spec.dual {
        let left_pct = dual.left_pct.clamp(0.0, 100.0);
        if left_pct > 0.0 {
            painter.line(
                arc_points(
                    ring_center,
                    radius,
                    start_angle,
                    (full_sweep / 2.0) * (left_pct / 100.0),
                    ui.ctx().pixels_per_point(),
                ),
                Stroke::new(6.0 * u, dual.left_color),
            );
        }
        let right_pct = dual.right_pct.clamp(0.0, 100.0);
        if right_pct > 0.0 {
            painter.line(
                arc_points(
                    ring_center,
                    radius,
                    start_angle + full_sweep,
                    -(full_sweep / 2.0) * (right_pct / 100.0),
                    ui.ctx().pixels_per_point(),
                ),
                Stroke::new(6.0 * u, dual.right_color),
            );
        }
        let divider_center = ring_center + vec2(0.0, -radius);
        painter.rect_filled(
            Rect::from_min_max(
                divider_center - vec2(1.5 * u, 6.0 * u),
                divider_center + vec2(1.5 * u, 6.0 * u),
            ),
            egui::CornerRadius::ZERO,
            Color32::from_rgb(0, 0, 0),
        );
    } else {
        let pct = spec.pct.clamp(0.0, 100.0);
        let sweep = full_sweep * (pct / 100.0);
        // Value arc proportional to pct.
        if pct > 0.0 {
            painter.line(
                arc_points(ring_center, radius, start_angle, sweep, ui.ctx().pixels_per_point()),
                Stroke::new(6.0 * u, spec.color),
            );
        }
    }

    // Centre display text, bold-ish white.
    painter.text(
        ring_center,
        Align2::CENTER_CENTER,
        &spec.display,
        FontId::new((size * 0.32).max(10.0 * u), FontFamily::Monospace),
        Color32::WHITE,
    );

    // Label below ring, small white.
    painter.text(
        ring_center + vec2(0.0, radius + 14.0 * u),
        Align2::CENTER_CENTER,
        &spec.label,
        FontId::new(10.0 * u, FontFamily::Monospace),
        Color32::WHITE,
    );
}

fn draw_grid(painter: &Painter, rect: Rect, u: f32) {
    let grid_stroke = Stroke::new(
        1.0 * u,
        Color32::from_rgba_unmultiplied(GREY.r(), GREY.g(), GREY.b(), 18),
    );
    for frac in [0.25, 0.5, 0.75] {
        let x = rect.left() + frac * rect.width();
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            grid_stroke,
        );
    }
    for frac in [1.0 / 3.0, 2.0 / 3.0] {
        let y = rect.top() + frac * rect.height();
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            grid_stroke,
        );
    }
}

fn draw_series(painter: &Painter, data: &VecDeque<f32>, color: Color32, rect: Rect, scale: f32, inverted: bool, u: f32) {
    let n = data.len();
    let mut points: Vec<Pos2> = Vec::with_capacity(n);
    for (i, &value) in data.iter().enumerate() {
        let x = if n > 1 {
            rect.left() + (i as f32 / (n - 1) as f32) * rect.width()
        } else {
            rect.center().x
        };
        let t = if inverted {
            1.0 - (value / scale).clamp(0.0, 1.0)
        } else {
            (value / scale).clamp(0.0, 1.0)
        };
        let y = rect.bottom() - t * rect.height(); // invert y
        points.push(Pos2::new(x, y));
    }

    let last = points.last().copied();
    if points.len() >= 2 {
        painter.add(egui::Shape::line(points, Stroke::new(1.5 * u, color)));
    }
    // Single dot at the last point (also covers the <2-points case).
    if let Some(last) = last {
        painter.add(egui::Shape::circle_filled(last, 2.5 * u, color));
    }
}

pub fn draw_sparkline_multi(
    ui: &mut egui::Ui,
    series: &[(&VecDeque<f32>, Color32, bool)],
    width: f32,
    height: f32,
    u: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    draw_grid(painter, rect, u);

    let scale = series
        .iter()
        .flat_map(|(data, _, _)| data.iter().copied())
        .fold(100.0f32, f32::max);

    for (data, color, inverted) in series {
        if data.is_empty() {
            continue;
        }
        draw_series(painter, data, *color, rect, scale, *inverted, u);
    }
    response
}

pub fn draw_pin(ui: &mut egui::Ui, center: Pos2, locked: bool, disabled: bool, u: f32) {
    if locked {
        ui.painter().circle_filled(center, 7.0 * u, Color32::from_rgb(239, 68, 68));
    } else {
        ui.painter().circle_stroke(center, 7.0 * u, Stroke::new(2.0 * u, Color32::from_rgb(220, 224, 235)));
    }
    if disabled {
        ui.painter().line(
            vec![
                center + vec2(-8.0 * u, 8.0 * u),
                center + vec2(8.0 * u, -8.0 * u),
            ],
            Stroke::new(2.0 * u, Color32::from_rgb(220, 224, 235)),
        );
    }
}
