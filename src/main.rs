#![cfg_attr(windows, windows_subsystem = "windows")]
mod adl;
mod config;
mod cputemp;
mod diskio;
mod fps;
mod gpu;
mod layout;
mod metrics;
mod overlay;
mod pdh;
mod pdh_gpu;
mod tray;
mod ui_expanded;
mod ui_gauges;
mod ui_mini;

use config::Settings;
use egui::{Color32, ViewportCommand};
use layout::{GREY, Layout};
use gpu::GpuMonitor;
use metrics::{History, Monitor, Snapshot};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use ui_gauges::{
    gauge_color, CPU_BASE, DualValues, GaugeSpec, GREEN, GPU_BASES, RAM_BASE, TEMP_COLOR,
    DUAL_LEFT_COLOR, DUAL_RIGHT_COLOR,
};

fn poll_secs(settings: &Settings) -> f64 {
    settings.poll_interval_secs.max(0.1)
}

fn pixel_shift_secs(settings: &Settings) -> u64 {
    settings
        .pixel_shift_interval_secs
        .clamp(
            *config::PIXEL_SHIFT_INTERVAL_RANGE.start(),
            *config::PIXEL_SHIFT_INTERVAL_RANGE.end(),
        ) as u64
}

fn make_spec(
    id: String,
    label: String,
    pct: f32,
    display: String,
    base: Color32,
    warn: f32,
    crit: f32,
) -> GaugeSpec {
    GaugeSpec {
        color: gauge_color(pct, warn, crit, base),
        id,
        label,
        pct,
        display,
        dual: None,
    }
}

fn dual_spec(id: &str, label: &str, left_sum: f64, right_sum: f64, scale: f32) -> GaugeSpec {
    let left_pct = (left_sum as f32 / scale * 100.0).clamp(0.0, 100.0);
    let right_pct = (right_sum as f32 / scale * 100.0).clamp(0.0, 100.0);
    GaugeSpec {
        id: id.to_string(),
        label: label.to_string(),
        pct: left_pct.max(right_pct),
        display: format!("{:.1}", left_sum.max(right_sum) / 1024.0 / 1024.0),
        color: DUAL_LEFT_COLOR,
        dual: Some(DualValues {
            left_pct,
            right_pct,
            left_color: DUAL_LEFT_COLOR,
            right_color: DUAL_RIGHT_COLOR,
        }),
    }
}

struct SensorState {
    snap: Snapshot,
    gpus: Vec<gpu::GpuInfo>,
    history: History,
}

fn sensor_worker(
    state: Arc<Mutex<Arc<SensorState>>>,
    interval_ms: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
) {
    let mut monitor = Monitor::new();
    let mut gpu_monitor = GpuMonitor::new();
    let mut history = History::new(120);
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let snap = monitor.refresh();
        let gpus = gpu_monitor.refresh();
        history.push("cpu", snap.cpu.pct);
        history.push("ram", snap.ram.pct);
        for gpu in &gpus {
            history.push(&format!("gpu{}", gpu.index), gpu.pct);
            if let Some(temp) = gpu.temp_c {
                history.push(&format!("gpu{}_temp", gpu.index), temp);
            }
            if gpu.has_vram_gauge() {
                history.push(&format!("gpu{}_vram", gpu.index), gpu.vram_pct.unwrap_or(0.0));
            }
        }
        if let Some(temp) = snap.cpu.temp_c {
            history.push("cpu_temp", temp);
        }
        for disk in &snap.disks {
            history.push(&format!("disk:{}:rd", disk.name), disk.read_bps as f32);
            history.push(&format!("disk:{}:wr", disk.name), disk.write_bps as f32);
        }
        for net in &snap.nets {
            history.push(&format!("net:{}:dn", net.name), net.down_bps as f32);
            history.push(&format!("net:{}:up", net.name), net.up_bps as f32);
        }
        let published = Arc::new(SensorState {
            snap,
            gpus,
            history: history.clone(),
        });
        *state.lock().unwrap_or_else(|e| e.into_inner()) = published;
        let ms = interval_ms.load(Ordering::Relaxed).max(100);
        // Sleep in slices so the stop flag is honoured promptly.
        let mut remaining = ms;
        while remaining > 0 && !stop.load(Ordering::Relaxed) {
            let slice = remaining.min(50);
            std::thread::sleep(Duration::from_millis(slice));
            remaining -= slice;
        }
    }
}

struct GaugesApp {
    settings: Settings,
    sensors: Arc<Mutex<Arc<SensorState>>>,
    sensor_stop: Arc<AtomicBool>,
    sensor_handle: Option<std::thread::JoinHandle<()>>,
    poll_interval_ms: Arc<AtomicU64>,
    show_settings: bool,
    last_autostart: bool,
    last_saved_json: String,
    applied_expanded: Option<bool>,
    last_applied_height: f32,
    last_applied_width: f32,
    last_window_level: Option<bool>,
    mini_locked: bool,
    pending_click_through: Option<bool>,
    layout: Layout,
    fps_counter: fps::FpsCounter,
    current_fps: Option<f32>,
    last_fps_query: std::time::Instant,
    last_monitor_key: Option<(f32, f32, f32)>,
    last_alternate_mode: bool,
    last_alternate_hotkey: String,
    last_tray_icon: Option<bool>,
    preserve_pin_next: bool,
    last_pixel_shift: std::time::Instant,
    pixel_shift_rng: u64,
    pixel_shift_anchor: Option<(i32, i32)>,
    show_about: bool,
    about_positioned: bool,
    mini_reorder: bool,
    mini_reorder_order: Vec<String>,
    mini_visible_count: Option<usize>,
}

impl GaugesApp {
    fn new(cc: &eframe::CreationContext<'_>, settings: Settings) -> Self {
        cc.egui_ctx.add_font(egui::epaint::text::FontInsert {
            name: "JetBrainsMono".into(),
            data: egui::FontData::from_static(include_bytes!("../JetBrainsMono-Regular.ttf")),
            families: vec![
                egui::epaint::text::InsertFontFamily {
                    family: egui::FontFamily::Monospace,
                    priority: egui::epaint::text::FontPriority::Highest,
                },
                egui::epaint::text::InsertFontFamily {
                    family: egui::FontFamily::Proportional,
                    priority: egui::epaint::text::FontPriority::Highest,
                },
            ],
        });
        let mut layout = Layout::fallback();
        layout.zoom = settings.user_zoom.clamp(layout::ZOOM_MIN, layout::ZOOM_MAX);
        cc.egui_ctx.set_zoom_factor(layout::SUPER_SAMPLE);
        layout.apply_style(&cc.egui_ctx);
        overlay::set_layout_scale(1.0, 1.0, layout.zoom, 1.0);
        let sensors = Arc::new(Mutex::new(Arc::new(SensorState {
            snap: metrics::empty_snapshot(),
            gpus: Vec::new(),
            history: History::new(120),
        })));
        let poll_interval_ms = Arc::new(AtomicU64::new(
            (poll_secs(&settings) * 1000.0) as u64,
        ));
        let sensor_stop = Arc::new(AtomicBool::new(false));
        let sensor_handle = std::thread::spawn({
            let sensors = Arc::clone(&sensors);
            let poll_interval_ms = Arc::clone(&poll_interval_ms);
            let sensor_stop = Arc::clone(&sensor_stop);
            move || sensor_worker(sensors, poll_interval_ms, sensor_stop)
        });

        let last_saved_json = serde_json::to_string(&settings).unwrap_or_default();
        overlay::set_autostart(settings.autostart);
        tray::set_context(cc.egui_ctx.clone());
        tray::init(settings.tray_icon, settings.alternate_mode, &settings.alternate_hotkey);
        let last_alternate_mode = settings.alternate_mode;
        let last_alternate_hotkey = settings.alternate_hotkey.clone();
        let last_tray_icon: Option<bool> = Some(settings.tray_icon);

        Self {
            last_autostart: settings.autostart,
            last_saved_json,
            settings,
            sensors,
            sensor_stop,
            sensor_handle: Some(sensor_handle),
            poll_interval_ms,
            show_settings: false,
            applied_expanded: None,
            last_applied_height: 0.0,
            last_applied_width: 0.0,
            last_window_level: None,
            mini_locked: false,
            pending_click_through: None,
            layout,
            fps_counter: fps::FpsCounter::start(),
            current_fps: None,
            last_fps_query: std::time::Instant::now(),
            last_monitor_key: None,
            last_alternate_mode,
            last_alternate_hotkey,
            last_tray_icon,
            preserve_pin_next: false,
            last_pixel_shift: std::time::Instant::now(),
            pixel_shift_rng: std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64 ^ 0x9E37_79B9_7F4A_7C15)
                .unwrap_or(0x9E37_79B9_7F4A_7C15)
                | 1,
            pixel_shift_anchor: None,
            show_about: false,
            about_positioned: false,
            mini_reorder: false,
            mini_reorder_order: Vec::new(),
            mini_visible_count: None,
        }
    }

    fn mini_count(&self) -> usize {
        self.mini_visible_count
            .unwrap_or_else(|| self.settings.selected.len())
            .max(1)
    }

    /// Persist settings iff they changed since the last successful save.
    /// The autostart side-effect and both bookkeeping advances happen only
    /// on a successful `save()`.
    fn save_if_changed(&mut self) {
        let Ok(current_json) = serde_json::to_string(&self.settings) else {
            return;
        };
        if current_json == self.last_saved_json {
            return;
        }
        if self.settings.save() {
            if self.settings.autostart != self.last_autostart {
                overlay::set_autostart(self.settings.autostart);
                self.last_autostart = self.settings.autostart;
            }
            self.last_saved_json = current_json;
        }
    }

    fn build_specs(&self, state: &SensorState) -> Vec<GaugeSpec> {
        let warn = self.settings.warn_threshold;
        let crit = self.settings.crit_threshold;
        let mut specs = Vec::new();

        let cpu_pct = state.snap.cpu.pct;
        specs.push(make_spec(
            "cpu".to_string(),
            "CPU".to_string(),
            cpu_pct,
            format!("{:.0}%", cpu_pct),
            CPU_BASE,
            warn,
            crit,
        ));

        let ram_pct = state.snap.ram.pct;
        specs.push(make_spec(
            "ram".to_string(),
            "RAM".to_string(),
            ram_pct,
            format!("{:.0}%", ram_pct),
            RAM_BASE,
            warn,
            crit,
        ));

        for gpu in state.gpus.iter() {
            let gpu_pct = gpu.pct;
            specs.push(make_spec(
                format!("gpu{}", gpu.index),
                format!("GPU {}", gpu.index),
                gpu_pct,
                format!("{:.0}%", gpu_pct),
                GPU_BASES[gpu.index % GPU_BASES.len()],
                warn,
                crit,
            ));
            if gpu.has_vram_gauge() {
                let pct = gpu.vram_pct.unwrap_or(0.0);
                specs.push(make_spec(
                    format!("gpu{}_vram", gpu.index),
                    format!("GPU {} VRAM", gpu.index),
                    pct,
                    format!("{:.0}%", pct),
                    RAM_BASE, // same base colour as RAM gauge
                    warn,
                    crit,
                ));
            }
            if let Some(temp) = gpu.temp_c {
                specs.push(make_spec(
                    format!("gpu{}_temp", gpu.index),
                    format!("GPU {}°", gpu.index),
                    temp.clamp(0.0, 100.0),
                    format!("{:.0}°", temp),
                    TEMP_COLOR,
                    warn,
                    crit,
                ));
            }
        }

        if let Some(temp) = state.snap.cpu.temp_c {
            specs.push(make_spec(
                "cpu_temp".to_string(),
                "CPU°".to_string(),
                temp.clamp(0.0, 100.0),
                format!("{:.0}°", temp),
                TEMP_COLOR,
                warn,
                crit,
            ));
        }

        // Dual-value gauges: Disk IO (read/write) and Network (down/up),
        // aggregated over all devices, scaled by history peak (floor 1 MiB/s).
        {
            let read_sum: f64 = state.snap.disks.iter().map(|d| d.read_bps).sum();
            let write_sum: f64 = state.snap.disks.iter().map(|d| d.write_bps).sum();
            let mut scale = 1_048_576.0f32;
            for disk in &state.snap.disks {
                for key in [
                    format!("disk:{}:rd", disk.name),
                    format!("disk:{}:wr", disk.name),
                ] {
                    scale = state
                        .history
                        .get(&key)
                        .iter()
                        .copied()
                        .fold(scale, f32::max);
                }
            }
            specs.push(dual_spec("disk_io", "Disk IO", read_sum, write_sum, scale));
        }
        {
            let down_sum: f64 = state.snap.nets.iter().map(|n| n.down_bps).sum();
            let up_sum: f64 = state.snap.nets.iter().map(|n| n.up_bps).sum();
            let mut scale = 1_048_576.0f32;
            for net in &state.snap.nets {
                for key in [
                    format!("net:{}:dn", net.name),
                    format!("net:{}:up", net.name),
                ] {
                    scale = state
                        .history
                        .get(&key)
                        .iter()
                        .copied()
                        .fold(scale, f32::max);
                }
            }
            specs.push(dual_spec("network", "Network", down_sum, up_sum, scale));
        }

        specs.push(GaugeSpec {
            id: "fps".to_string(),
            label: "FPS".to_string(),
            pct: self.current_fps.map_or(0.0, |f| f.clamp(0.0, 100.0)),
            display: match self.current_fps {
                Some(f) => format!("{:.0}", f),
                None => "—".to_string(),
            },
            color: match self.current_fps {
                Some(f) if f < 30.0 => TEMP_COLOR,      // 0-29 red
                Some(f) if f <= 60.0 => Color32::from_rgb(245, 158, 11),   // 30-60 yellow
                Some(_) => GREEN,                 // 61+ green
                None => GREY, // no reading: grey
            },
            dual: None,
        });

        specs
    }

    /// Count of `selected` ids that resolve to a current spec, deduplicated
    /// (mirrors the mini draw's filtered list). Stale ids not in `specs`
    /// do not inflate the mini window width.
    fn mini_visible_len(specs: &[GaugeSpec], selected: &[String]) -> usize {
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        selected
            .iter()
            .filter_map(|id| specs.iter().find(|s| &s.id == id))
            .filter(|spec| seen.insert(spec.id.as_str()))
            .count()
            .max(1)
    }

    fn mini_size(&self, count: usize) -> (f32, f32) {
        let w = self.layout.mini_w(count);
        let h = if self.mini_reorder {
            self.layout.mini_reorder_h()
        } else {
            self.layout.mini_h()
        };
        (w, h)
    }

    fn resize_for_mode(
        &mut self,
        ctx: &egui::Context,
        expanded: bool,
        specs: Option<&[GaugeSpec]>,
    ) {
        if expanded {
            let h = self.layout.expanded_h_ref();
            let w = self.layout.expanded_w() + if self.show_settings { self.layout.settings_w() } else { 0.0 };
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(w, h)));
        } else {
            let n = match specs {
                Some(specs) => Self::mini_visible_len(specs, &self.settings.selected),
                None => self.mini_count(),
            };
            let (w, h) = self.mini_size(n);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(w, h)));
        }
    }

    fn apply_mode(
        &mut self,
        ctx: &egui::Context,
        expanded: bool,
        preserve_pin: bool,
        specs: &[GaugeSpec],
    ) {
        self.last_applied_height = 0.0;
        self.last_applied_width = 0.0;
        self.resize_for_mode(ctx, expanded, Some(specs));
        overlay::install_pin_hook();
        if !preserve_pin {
            self.mini_locked = false;
            self.pending_click_through = None;
            overlay::set_click_through(false);
        }
    }
}

impl eframe::App for GaugesApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.mini_locked {
            [0.055, 0.07, 0.125, 0.0]
        } else if self.settings.expanded {
            [0.055, 0.07, 0.125, 1.0]
        } else {
            [0.0, 0.0, 0.0, 0.0]
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(on) = self.pending_click_through {
            if self.last_window_level == Some(!self.settings.expanded || self.mini_locked) {
                self.pending_click_through = None;
                overlay::set_click_through(on);
            }
        }
        self.poll_interval_ms.store((poll_secs(&self.settings) * 1000.0) as u64, Ordering::Relaxed);
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        if self.settings.pixel_shifting {
            if pointer_down {
                self.last_pixel_shift = std::time::Instant::now();
            } else if self.last_pixel_shift.elapsed()
                >= Duration::from_secs(pixel_shift_secs(&self.settings))
            {
                let _ = overlay::shift_window_randomly(&mut self.pixel_shift_rng, &mut self.pixel_shift_anchor);
                self.last_pixel_shift = std::time::Instant::now();
            }
        } else {
            self.last_pixel_shift = std::time::Instant::now();
            self.pixel_shift_anchor = None;
        }

        // The window can only move via drag, which ends on release; clamping
        // every pointer-up frame wastes Win32 validation on each mouse move.
        if ctx.input(|i| i.pointer.any_released()) {
            overlay::clamp_window_to_screen();
            if let Some(ir) = ctx.input(|i| i.viewport().inner_rect) {
                let pos = [ir.min.x, ir.min.y];
                if self.settings.window_pos != Some(pos) {
                    self.settings.window_pos = Some(pos);
                }
            }
            if ctx
                .data(|d| d.get_temp::<bool>(egui::Id::new("window_drag_active")).unwrap_or(false))
            {
                self.pixel_shift_anchor = if self.settings.pixel_shifting {
                    overlay::window_origin()
                } else {
                    None
                };
            }
        }

        let n = overlay::pin_toggle_pending();
        if n > 0 && self.mini_locked {
            self.mini_locked = false;
            self.pending_click_through = Some(false);
        }
        if n > 0 {
            ctx.request_repaint();
        }

        let poll_duration = Duration::from_secs_f64(poll_secs(&self.settings));
        let shift_remaining = if self.settings.pixel_shifting {
            Duration::from_secs(pixel_shift_secs(&self.settings))
                .saturating_sub(self.last_pixel_shift.elapsed())
        } else {
            poll_duration
        };
        ctx.request_repaint_after(poll_duration.min(shift_remaining));
        let want_topmost = !self.settings.expanded || self.mini_locked;
        if self.last_window_level != Some(want_topmost) {
            self.last_window_level = Some(want_topmost);
            ctx.send_viewport_cmd(if want_topmost {
                ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop)
            } else {
                ViewportCommand::WindowLevel(egui::WindowLevel::Normal)
            });
            ctx.request_repaint();
        }

        let (monitor_size, native_ppp) = ctx.input(|i| {
            let v = i.viewport();
            (v.monitor_size, v.native_pixels_per_point)
        });
        let key = (
            monitor_size.map_or(0.0, |m| m.x),
            monitor_size.map_or(0.0, |m| m.y),
            native_ppp.unwrap_or(1.0),
        );
        if Some(key) != self.last_monitor_key {
            self.last_monitor_key = Some(key);
            let z = self.layout.zoom;
            self.layout = Layout::from_monitor(monitor_size, native_ppp, z);
            overlay::set_layout_scale(
                self.layout.sx,
                self.layout.sy,
                self.layout.zoom,
                native_ppp.unwrap_or(1.0),
            );
            self.layout.apply_style(ctx);
            self.last_applied_height = 0.0;
            self.last_applied_width = 0.0;
            // Specs not built yet this frame; apply_mode after the draw
            // re-sizes from the current specs, so this fallback is only
            // a first-frame approximation.
            self.resize_for_mode(ctx, self.settings.expanded, None);
        }

        if self.last_fps_query.elapsed()
            >= Duration::from_secs_f64(poll_secs(&self.settings))
        {
            self.last_fps_query = std::time::Instant::now();
            self.current_fps = fps::foreground_pid().and_then(|pid| self.fps_counter.fps(pid));
        }
        let state = self.sensors.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let specs = self.build_specs(&state);
        let snap = &state.snap;
        let gpus = &state.gpus;
        let history = &state.history;
        let selected = self.settings.selected.clone();
        let mini_opacity = if self.mini_locked { self.settings.mini_opacity } else { 1.0 };
        if self.settings.alternate_mode != self.last_alternate_mode
            || self.settings.alternate_hotkey != self.last_alternate_hotkey
        {
            tray::update_hotkey(self.settings.alternate_mode, &self.settings.alternate_hotkey);
            self.last_alternate_mode = self.settings.alternate_mode;
            self.last_alternate_hotkey = self.settings.alternate_hotkey.clone();
        }
        if self.last_tray_icon != Some(self.settings.tray_icon) {
            tray::set_icon_visible(self.settings.tray_icon);
            overlay::set_taskbar_visible(!self.settings.tray_icon);
            self.last_tray_icon = Some(self.settings.tray_icon);
        }
        if tray::take_about_request() {
            self.show_about = true;
            self.about_positioned = false;
        }
        if tray::take_exit_request() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if tray::take_hotkey_toggle() && self.settings.alternate_mode {
            self.settings.expanded = !self.settings.expanded;
            self.preserve_pin_next = true;
            ctx.request_repaint();
        }
        let mut expanded = self.settings.expanded;
        if (self.layout.zoom - self.settings.user_zoom).abs() > 1e-6 {
            self.settings.user_zoom = self.layout.zoom;
        }
        let settings = &mut self.settings;
        let show_settings = &mut self.show_settings;
        let mut content_height = 0.0f32;

        let expanded_fill = if self.mini_locked {
            Color32::from_rgba_unmultiplied(14, 18, 32, (255.0 * settings.mini_opacity) as u8)
        } else {
            Color32::from_rgb(14, 18, 32)
        };
        let frame = if expanded {
            egui::Frame::none().fill(expanded_fill).inner_margin(egui::Margin {
                left: self.layout.w(12.0).round() as i8,
                right: self.layout.w(12.0).round() as i8,
                top: 0,
                bottom: self.layout.h(12.0).round() as i8,
            })
        } else {
            egui::Frame::none().fill(Color32::TRANSPARENT)
        };
        let mut drew_expanded = false;
        let mut mini_action = ui_mini::MiniAction::None;
        let mut mini_visible: Option<usize> = None;
        egui::CentralPanel::default()
            .frame(frame)
            .show(ctx, |ui| {
                if expanded {
                    drew_expanded = true;
                    content_height = ui_expanded::show(
                        ui,
                        &snap,
                        &gpus,
                        &specs,
                        &history,
                        settings,
                        &mut expanded,
                        show_settings,
                        &mut self.show_about,
                        &mut self.mini_locked,
                        &mut self.pending_click_through,
                        &mut self.layout,
                        &mut self.mini_reorder,
                        &mut self.mini_reorder_order,
                    );
                } else {
                    let (action, visible) = ui_mini::show(ui, &specs, &selected, mini_opacity, &mut expanded, &mut self.mini_locked, &mut self.pending_click_through, &mut self.layout, self.mini_reorder, &mut self.mini_reorder_order);
                    mini_action = action;
                    mini_visible = Some(visible);
                }
            });
        if let Some(visible) = mini_visible {
            self.mini_visible_count = Some(visible);
        }
        if matches!(mini_action, ui_mini::MiniAction::ApplyAndSave) {
            self.settings.selected = self.mini_reorder_order.clone();
            self.mini_reorder = false;
            self.settings.expanded = true;
            expanded = true;
            self.show_settings = true;
        }

        if self.show_about {
            let mut builder = egui::ViewportBuilder::default()
                .with_title("About Rusty Gauges")
                .with_inner_size(egui::vec2(360.0, 320.0))
                .with_min_inner_size(egui::vec2(320.0, 300.0))
                .with_always_on_top();
            if !self.about_positioned {
                let (mon, _) = ctx.input(|i| (i.viewport().monitor_size, ()));
                let (mx, my) = mon.map(|m| (m.x, m.y)).unwrap_or((1920.0, 1080.0));
                builder = builder.with_position(egui::pos2(((mx - 360.0) / 2.0).max(0.0), ((my - 320.0) / 2.0).max(0.0)));
                self.about_positioned = true;
            }
            let mut close_btn = false;
            let close = ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("about"), builder, |child_ctx, _class| {
                if child_ctx.input(|i| i.viewport().close_requested()) { return true; }
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(Color32::from_rgb(220, 220, 220)).inner_margin(egui::Margin::same(16)))
                    .show(child_ctx, |ui| {
                        let btn_h = 48.0;
                        egui::ScrollArea::vertical()
                            .id_source("about_text")
                            .max_height((ui.available_height() - btn_h).max(60.0))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.heading(egui::RichText::new("About Rusty Gauges").color(Color32::BLACK));
                                });
                                ui.vertical_centered(|ui| {
                                    ui.label(egui::RichText::new("v1.0").color(Color32::BLACK));
                                });
                                ui.add_space(30.0);
                                ui.label(egui::RichText::new("This app was created entirely be feeding a picture of MiniMon in to Muse Glimmer 1.5, and giving it some direction on functionality.\n\nRusty Gauges is meant only to give the user a general idea of system resource usage in an easy-to-use format - it is not meant for exact accuracy.\n\nFeel free to use it, abuse it, and modify it.").color(Color32::BLACK));
                                ui.add_space(16.0);
                                ui.separator();
                                ui.add_space(16.0);
                                ui.vertical_centered(|ui| {
                                    ui.heading(egui::RichText::new("User Manual").color(Color32::BLACK));
                                });
                                ui.add_space(30.0);
                                ui.label(egui::RichText::new("Reading the gauges:\n- Each gauge shows how much of something is in use.\n- Green means OK. Yellow means warning. Red means critical.\n\nBig and small views:\n- The big view shows more detail. The small view shows only a few gauges.\n- Double-click a gauge to switch between the big and small views.\n\nPinning:\n- Right-click the pin circle to keep the window on screen.\n- To unpin, hold Ctrl+Shift and right-click the pin.\n\nSettings:\n- Click the gear icon to open Settings.\n- Drag gauges to change their order.\n- Use the checkboxes to show or hide a gauge or its sparkline.\n- Use the sliders for the refresh rate, pinned opacity, and warning thresholds.\n\nChoosing small-view gauges:\n- In Settings, use \"Re-order the mini gauges\" to pick the small-view gauges.\n- Press Apply and Save to keep your choice.\n\nTray icon:\n- Click the tray icon to hide or show the gauges.\n\nAlternate mode shortcut:\n- Press Ctrl+Shift+F12 (the default) to switch to the other view.\n\nPixel shifting:\n- The gauges slowly move a little. This is anti burn-in protection.\n\nResizing:\n- Drag the small square in the bottom corner to make the window bigger or smaller.\n\nStart on Windows login:\n- Turn on Start on Windows login in Settings to start when Windows starts.").color(Color32::BLACK));
                            });
                        ui.add_space((btn_h - 25.0) / 2.0);
                        ui.vertical_centered(|ui| {
                            if ui.add(egui::Button::new(egui::RichText::new("Close").color(Color32::WHITE).size(13.0)).min_size(egui::vec2(67.0, 25.0))).clicked() {
                                close_btn = true;
                            }
                        });
                    });
                close_btn
            });
            if close {
                self.show_about = false;
                self.about_positioned = false;
            }
        }

        if self.pending_click_through.is_some() {
            ctx.request_repaint();
        }

        if self.applied_expanded != Some(expanded) {
            self.applied_expanded = Some(expanded);
            if expanded != self.settings.expanded {
                self.settings.expanded = expanded;
            }
            let preserve = self.preserve_pin_next;
            self.preserve_pin_next = false;
            self.apply_mode(ctx, expanded, preserve, &specs);
        }

        if !expanded {
            if let Some(ir) = ctx.input(|i| i.viewport().inner_rect) {
                // Share mini_size/mini_visible_len with resize_for_mode;
                // specs are current here, unlike a pre-draw mini_count.
                let n_filtered = Self::mini_visible_len(&specs, &self.settings.selected);
                let (tw, th) = self.mini_size(n_filtered);
                if (ir.width() - tw).abs() > 1.0 || (ir.height() - th).abs() > 1.0 {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(tw, th)));
                }
            }
        }

        if drew_expanded {
            // corner_handles may have changed zoom inside the panel, so
            // content_height was measured at the old zoom. Defer the
            // post-panel resize to next frame instead of overwriting the
            // corner-drag InnerSize with a stale-height size.
            if ctx
                .data(|d| d.get_temp::<bool>(egui::Id::new("corner_zoom_changed")).unwrap_or(false))
            {
                ctx.data_mut(|d| d.remove::<bool>(egui::Id::new("corner_zoom_changed")));
                self.last_applied_height = 0.0;
                self.last_applied_width = 0.0;
            } else {
            let desired_h = (content_height + self.layout.h(16.0)).max(self.layout.h(200.0));
            let desired_w = self.layout.expanded_w() + if self.show_settings { self.layout.settings_w() } else { 0.0 };
            if desired_h.is_finite()
                && ((desired_h - self.last_applied_height).abs() > 1.0
                    || (desired_w - self.last_applied_width).abs() > 1.0)
            {
                self.last_applied_height = desired_h;
                self.last_applied_width = desired_w;
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(
                    desired_w,
                    desired_h,
                )));
            }
            }
        }

        self.save_if_changed();
    }
}

impl Drop for GaugesApp {
    fn drop(&mut self) {
        self.save_if_changed();
        self.sensor_stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.sensor_handle.take() {
            // Do not block shutdown on a hung refresh(): detach.
            std::mem::forget(handle);
        }
        tray::stop();
    }
}

fn load_icon() -> Option<egui::IconData> {
    extract_png_entry(include_bytes!("../icon.ico")).and_then(decode_png_rgba)
}

fn extract_png_entry(data: &[u8]) -> Option<&[u8]> {
    const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    if data.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes(data[0..2].try_into().ok()?);
    let icon_type = u16::from_le_bytes(data[2..4].try_into().ok()?);
    let count = u16::from_le_bytes(data[4..6].try_into().ok()?) as usize;
    if reserved != 0 || icon_type != 1 || count == 0 {
        return None;
    }
    if data.len() < 6 + 16 * count {
        return None;
    }
    let mut best: Option<(usize, usize, usize)> = None; // (area, offset, size)
    for i in 0..count {
        let entry = &data[6 + i * 16..6 + (i + 1) * 16];
        let width_byte = entry[0];
        let width = if width_byte == 0 { 256 } else { width_byte as usize };
        let height_byte = entry[1];
        let height = if height_byte == 0 { 256 } else { height_byte as usize };
        let area = width * height;
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        if size == 0
            || size < PNG_SIGNATURE.len()
            || match offset.checked_add(size) {
                Some(end) => end > data.len(),
                None => true,
            }
        {
            continue;
        }
        if data[offset..offset + PNG_SIGNATURE.len()] != PNG_SIGNATURE {
            continue;
        }
        if best.map_or(true, |(best_area, _, _)| area > best_area) {
            best = Some((area, offset, size));
        }
    }
    let (_, offset, size) = best?;
    Some(&data[offset..offset + size])
}

// Decode an embedded PNG to 8-bit RGBA via the `png` crate, expanding
// palette/grayscale/low-depth inputs and adding an alpha channel.
fn decode_png_rgba(data: &[u8]) -> Option<egui::IconData> {
    use png::{BitDepth, ColorType, Decoder, Transformations};
    use std::io::Cursor;
    let mut decoder = Decoder::new(Cursor::new(data));
    decoder.set_transformations(Transformations::EXPAND | Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if info.color_type != ColorType::Rgba || info.bit_depth != BitDepth::Eight {
        return None;
    }
    rgba.truncate(info.buffer_size());
    if rgba.len() != info.width as usize * info.height as usize * 4 {
        return None;
    }
    Some(egui::IconData {
        rgba,
        width: info.width,
        height: info.height,
    })
}

fn main() {
    let settings = Settings::load();
    let initial_size = [layout::REF_EXPANDED_W, layout::REF_EXPANDED_H];

    let mut builder = egui::ViewportBuilder::default()
        .with_title("Rusty Gauges")
        .with_inner_size(egui::vec2(initial_size[0], initial_size[1]))
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false);
    if settings.tray_icon {
        // Startup-only: egui 0.31 has `with_taskbar`, not `with_taskbar_icon`.
        builder = builder.with_taskbar(false);
    }
    if let Some(icon) = load_icon() {
        builder = builder.with_icon(icon);
    }
    if let Some(pos) = settings.window_pos {
        let (min_x, min_y, sw, sh) = overlay::virtual_screen_bounds().unwrap_or((0, 0, layout::REF_W as i32, layout::REF_H as i32));
        let max_x = (min_x + sw - 100).max(min_x);
        let max_y = (min_y + sh - 100).max(min_y);
        let cx = pos[0].clamp(min_x as f32, max_x as f32);
        let cy = pos[1].clamp(min_y as f32, max_y as f32);
        builder = builder.with_position(egui::pos2(cx, cy));
    }
    if settings.expanded == false {
        builder = builder.with_always_on_top();
    }
    let viewport = builder;

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let settings_for_app = settings.clone();
    if let Err(err) = eframe::run_native(
        "Rusty Gauges",
        native_options,
        Box::new(move |cc| Ok(Box::new(GaugesApp::new(cc, settings_for_app.clone())))),
    ) {
        eprintln!("Rusty Gauges failed: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_icon_decodes_icon_ico() {
        let icon = load_icon().unwrap();
        assert!(icon.width > 0);
        assert_eq!(icon.width, icon.height);
        assert_eq!(icon.rgba.len(), (icon.width as usize) * (icon.height as usize) * 4);
    }
}
