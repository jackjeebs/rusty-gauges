# Rusty Gauges

Windows desktop gauges/overlay app written in Rust with eframe/egui. It shows
live system vital signs — CPU, GPU, memory, temperatures, disk and network
throughput, foreground-app FPS, and battery — in an always-on-top window that
stays visible even over games.

![Rusty Gauges](rustygauges.png)

## Features

### Expanded view
- Ring gauges in a 4-per-row grid, each with a live value and label.
- History sparklines for CPU, memory, GPUs, VRAM, disks, and network
  adapters, with a time/value grid behind each one.
- Status pills along the bottom: uptime, process count, and a battery icon
  (charge blocks plus a charging indicator).
- Draggable and resizable, and kept inside the monitor bounds.

### Mini view
- Shows only the gauges you select, in the order you arrange them.
- Always-on-top, with user-set transparency.
- **Pin** (right-click the pin icon) makes the window click-through and
  immovable, at the pinned opacity from Settings. Right-click the pin again
  to unpin.

### Gauges
- CPU usage and temperature
- GPU usage, temperature, and VRAM (NVIDIA via NVML, AMD via ADL/PDH)
- RAM usage
- FPS of the foreground app (via native ETW)
- Disk I/O — split gauge, blue read / orange write
- Network — split gauge, blue download / orange upload

### Settings
Settings open in a separate window attached to the main one.

- Drag-and-drop to reorder gauges, sparklines, and mini gauges; show/hide
  gauges, sparklines, and status pills
- Poll interval (0.1–5.0 s), warning/critical thresholds, pinned opacity
- Start on Windows login, tray icon (right-click menu: Exit, About…)
- Alternate-mode hotkey (default `Ctrl+Shift+F12`) to toggle expanded/mini
- Pixel shifting — small bounded random window shifts on a timer, to reduce
  burn-in on static displays

Settings and window position are saved automatically.

## Download

Grab `gauges.exe` from the [latest release](https://github.com/jackjeebs/rusty-gauges/releases)
and run it directly. No installer.

## Requirements

- Windows
- Rust toolchain (only to build from source)

## Build

```sh
cargo build --release
```

## Run

```sh
target\release\gauges.exe
```

## Notes

- `build.rs` embeds `icon.ico` into the executable on Windows.
- The JetBrains Mono font is bundled as `JetBrainsMono-Regular.ttf` and embedded in the executable.

## License

MIT
