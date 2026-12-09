# Hillview

Dynamic wallpaper: a cartoon city seen from a hill. See [PLAN.md](PLAN.md).

## Status

| Phase | State |
|---|---|
| P0 skeleton, preview, shader hot reload, config | done (verified on Linux with software Vulkan) |
| P0 Windows desktop embedding | **works on 24H2** with wgpu: `hillview --desktop` (needs `WS_EX_LAYERED` on the child window and the DX12 backend; Vulkan is not composited). Not yet: DPI/hotplug/Explorer restart (P5) |
| Time scale + time zone, sun, accent-colour logic | done in `hillview-core` (unit tested) |
| Writing the OS accent colour on Windows | not written; run `tools/accent-spike.ps1` first (PLAN §15.3) |
| P1 sky and clouds | next |

## Try it

```
cargo run -p hillview -- --preview --layout layouts/two-far.toml
cargo run -p hillview -- --layout layouts/stacked.toml --screenshot out.png   # no display needed
cargo test --workspace
```

Preview keys: `[` `]` change the time speed, `Home` back to real time, `Esc` quit.
Edit `shaders/monitors.wgsl`, the layout file or `config.toml` while it runs and
the change is picked up (a broken shader keeps the previous one and prints the error).

Config is read from `%APPDATA%\hillview\config.toml` (Linux: `~/.config/hillview/config.toml`);
see `config.example.toml`.

Desktop mode (Windows): `cargo run -p hillview -- --desktop --seconds 20` puts one wgpu window
per monitor behind the icons, flat colours with a slow pulse. It cannot be closed by keyboard;
it stops after `--seconds` (0 = until killed).

## Windows checks that need your machine

1. `cargo run -p hillview-platform --bin embed-spike -- --seconds 20`
   Expected: a different colour behind the icons on every monitor.
   If it fails or looks wrong, run it with `--dump` and send the output (PLAN §8.1, 24H2 layout).
2. `tools/accent-spike.ps1` (PLAN §15.3).
