# Hillview

Dynamic wallpaper: a cartoon city seen from a hill. See [PLAN.md](PLAN.md).

## Status

| Phase | State |
|---|---|
| P0 skeleton, preview, shader hot reload, config | done (verified on Linux with software Vulkan) |
| P0 Windows desktop embedding | **works on 24H2** with wgpu: `hillview --desktop` (needs `WS_EX_LAYERED` on the child window and the DX12 backend; Vulkan is not composited). Not yet: DPI/hotplug/Explorer restart (P5) |
| Time scale + time zone, sun, accent-colour logic | done in `hillview-core` (unit tested) |
| Writing the OS accent colour on Windows | not written; run `tools/accent-spike.ps1` first (PLAN §15.3) |
| P1 sky, sun, moon (phase), stars, clouds shared across monitors | done (offscreen tests + checked on the real desktop; ground is a flat placeholder until P2) |
| P2 ground: worldgen, G-buffer bake, toon lighting, harbour/ridge edges, duplicate/split | done (no windows lit yet: P3) |
| P2.5 place search + weather (Open-Meteo): cloud cover, overcast, fog; rain/snow particles come in P3.5 | done (opt-in, see below) |
| P3 night: windows light up at dusk and thin out late, street and pier lamps, window bloom, god rays from a low sun | done (city glow dome, moonlit ground not yet) |
| P3.5 rain (wind-slanted, 3 depth layers), snow, lightning, ground splashes, puddles, wet/snow that lingers after the weather | done |
| P4 audio-reactive lights: system sound (WASAPI loopback) -> bass pulses the bloom, mids flicker windows, highs sparkle; auto gain, calm when silent, stronger at night | done (see `--audio demo`) |
| P6 panorama: `ground_mode = "panorama"` makes one wide scene across all monitors (sky width, bezel gaps hidden), city anchored over the primary monitor, outskirts fade to open country | done; performance measured (see below) |
| P5 Windows polish: tray icon (pause, open/reload config, start with Windows, quit), monitor hotplug / DPI change / Explorer restart rebuild, no drawing under full-screen windows, battery frame rate, config hot reload | done: native settings window (tray > 설정 열기…, or `hillview --settings`) with place search, weather, audio, display; lost-GPU recovery |

## Try it

```
cargo run -p hillview -- --preview --layout layouts/two-far.toml
cargo run -p hillview -- --layout layouts/stacked.toml --screenshot out.png   # no display needed
cargo test --workspace
```

Place and weather (both off the network unless you ask): `hillview --search 원주` lists matching places;
put `query = "원주시"` under `[location]` to use one (the name is sent to Open-Meteo once and cached).
`[weather] enabled = true` fetches the current weather for those coordinates every 15 minutes (cached,
fair weather after 3 h without data, never with a scaled or fixed clock). `--weather rain` or
`[weather] override = "fog"` forces a preset with no network.

`hillview --list-audio` shows the output devices; `[audio] device = "name part"` picks which one to follow (empty = default output).
`hillview --audio-test` prints the live low/mid/high bars so you can check the capture without the wallpaper.
`--audio demo` (or `--audio 0.9,0.5,0.2`) fakes the music for testing; `[audio] enabled/sensitivity/day_reaction` tune the real thing.

Try a time of day: add `--at 2026-12-05T17:20:00` (config time zone) to `--preview` or `--screenshot`;
with `--screenshot`, `--seconds N` is how far the clouds have drifted.
`display.ground_mode = "split"` (config) shows a different district on each monitor.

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

## Notes

- `--desktop` renders on the GPU that drives the primary monitor (DXGI), not the "low power" one:
  presenting from another adapter copied every frame through system memory and kept the
  integrated GPU about 97 % busy here. On the display GPU (RTX 3080) it is about 1-6 % at 30 fps
  (noisy counters, a weaker GPU will show more).
- The frame rate follows `display.fps` in both preview and desktop mode.

## Performance (measured, 3D engine of the hillview process, both monitors drawing: 2560x1440 + 3840x2160@150 %)

| scene | RTX 3080 | iGPU (UHD 630, half-res) |
|---|---|---|
| day, clear | about 1 % | about 7 % |
| dusk | about 1.5 % | about 9 % |
| night | about 2 % | about 4-10 % |

Counters are noisy (idle GPU clocks inflate the percentage); frames are only drawn when something visible moves.
Clouds are sprites baked on the CPU at start-up (about a second) and lit by the shader, so they cost little per frame.

## Frame API for other programs (127.0.0.1 only)

`[api] enabled = true` (default), `port = 47931`. Nothing is rendered until someone asks.

- `GET /info`: JSON, `version`, `preview_width`, `keep_alive_seconds`, and per monitor `index`, `x`, `y`, `width`, `height`, `scale`, `primary`, `preview {width, height}`, `frame` (counter), `rendering`.
- `GET /frame/{n}.jpg`: the latest frame of monitor `n` (same order as `/info`; the primary monitor is 0), 480 px wide, JPEG quality 80, with `ETag` (`If-None-Match` answers 304) and `Cache-Control: no-store`; also `X-Frame-Number`. A request marks the monitor as wanted for 5 seconds: small frames (about 10 per second) are rendered only while requests keep coming, then it stops. The first request waits up to 2 s for a frame (503 + `Retry-After` if none).
- Requests whose `Host` is not `127.0.0.1:port` or `localhost:port` get 403. Frames are served even while the wallpaper is paused or covered by a full-screen window.
