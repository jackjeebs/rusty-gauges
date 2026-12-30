# Rusty Gauges

Windows desktop gauges/overlay app written in Rust with eframe/egui.

## Requirements

- Windows
- Rust toolchain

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
