# Nettle

A sleek, frosted native **COSMIC Desktop** screen recorder and non-destructive visual timeline video editor, built in Rust with `libcosmic`.

## Features

- **Frosted Dual-Mode Interface (`Record` | `Edit`):** Translucent COSMIC UI synced with your system theme and accent color. **Edit Mode** unlocks automatically as soon as you finish a recording or open/drop an existing video file (`MP4`, `MKV`, `WebM`, `MOV`).
- **Wayland-Native Screen Recording:** Uses the XDG Desktop Portal (`ScreenCast` via `ashpd`) + PipeWire + GStreamer to capture:
  - **Full Screen** — native COSMIC display picker
  - **Single App** — individual window capture
  - **Cropped Area** — live preview with an interactive 8-handle frosted crop box and pixel dimensions (`W × H`)
- **Independent System Audio & Microphone Tracks:** Capture desktop audio (`A1`) and microphone (`A2`) simultaneously as separate Matroska tracks so you can balance, mute, slice, or offset them cleanly in Edit Mode.
- **Visual Multi-Track Timeline (`Edit Mode`):**
  - Scrubbable time ruler, crimson playhead, zoom (`Ctrl`/scroll or zoom buttons/slider), and magnetic edge & playhead snapping.
  - **Video Track (`V1`)** + **Audio Tracks (`A1` / `A2`)** with real rendered audio peak waveforms and smooth 20 fps streaming preview playback synchronized to live `rodio` timeline audio mixing.
  - **Slice (`S`)** clips at the playhead, **Trim** left/right clip edges, **Unlink / Link (`U`)** audio from video, **Drag** cut video & audio sections independently, **Delete (`Del`) / Ripple Delete (`Shift+Del`)**, per-track Mute + per-clip Gain/Mute, and full **Undo / Redo**.
  - **Spatial Video Crop (`C`)** right on the preview stage with corner/edge handles and aspect ratio presets (`Free`, `16:9`, `4:3`, `1:1`, `9:16`).
- **Multi-Format Export (`Ctrl+E`):** Compiles the non-destructive timeline (cuts, gaps, reordered clips, spatial crops, unlinked audio delays/gains/mutes) via `ffmpeg` to **MP4 (H.264)**, **WebM (VP9)**, **MKV**, or **Animated GIF** with live progress tracking.
- **Frosted Settings Window (`Ctrl+,`):** Configure recordings folder, cursor visibility, separate Mic track (`A2`), auto-open Edit Mode, frosted glass opacity, and default export format/quality.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Space` | Play / Pause preview in Edit Mode |
| `S` | Slice clip(s) at playhead |
| `U` | Unlink / Link selected video & audio |
| `C` | Toggle Spatial Video Crop overlay |
| `Delete` / `Backspace` | Delete selected clip (leave gap) |
| `Shift+Delete` | Ripple Delete selected clip (close gap) |
| `,` / `.` | Step playhead backward / forward |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo timeline edit |
| `Ctrl+O` | Open existing video into Edit Mode |
| `Ctrl+E` | Open Export Video window |
| `Ctrl+,` | Open Settings window |

## Requirements

- Wayland desktop with XDG Desktop Portal ScreenCast + PipeWire (e.g. **COSMIC Desktop**)
- `gst-launch-1.0` with `pipewiresrc`, `pulsesrc`, `x264enc`, `opusenc`, `matroskamux`
- `ffmpeg` and `ffprobe`

## Running

```bash
cargo run
```

For an optimized release build:

```bash
cargo run --release
```

## Flatpak & COSMIC Store

### 1. Build & Install Locally as a Flatpak

```bash
./flatpak/build-local.sh
flatpak run io.github.tealeafshark.Nettle
```

### 2. Publishing to Flathub & COSMIC Store

COSMIC Store automatically discovers native COSMIC apps from Flathub that include `<provides><id>com.system76.CosmicApplication</id></provides>` (already configured in `resources/app.metainfo.xml`).
