# Dub Fitter

Dub Fitter is a Windows app that fits a dubbed audio track to a different
release of the same film or episode, and muxes the result into an MKV.

Dubs are often made for another cut: a different frame rate, extra logos, ad
breaks, or small drifts. Dub Fitter finds those differences, lets you check and
correct them on a timeline, and re-encodes as little as possible. Untouched
audio frames are copied bit for bit; only the changed stretches are encoded and
spliced in. It is built with Ukrainian dubs in mind, but the sync itself doesn't
depend on the language.

## What it does

- **Sync:** compares the dub with the original-language track and builds an edit
  list of cuts, fills and offsets. Handles constant drift, frame-rate changes
  (such as 25 → 23.976) and dubs whose speed varies.
- **Timeline editor:** waveforms, spectrograms, video preview, sync by hand, and
  a full undo history.
- **Ad detection:** finds studio promos and inserted ads, using speech
  recognition and, if you add your own key, an LLM. You decide what to mute, cut
  or keep.
- **Render and check:** AC-3, E-AC-3, TrueHD, AAC and DTS, followed by automatic
  checks of sync, loudness and joins.
- **Subtitles:** shifts SRT, ASS and PGS along with the edits, and syncs
  subtitles to speech.
- **Mux:** track layout and names, chapters, tags, covers, fonts and release
  naming.
- **Seasons:** matches episodes and applies one setup to all of them.

## Install

You need 64-bit Windows 10 or 11.

1. Download `DubFitter-<version>-windows-x64.zip` from
   [Releases](https://github.com/vanchaxy/dubfit/releases) and unpack it to a
   folder you can write to.
2. Run `dubfit-gui.exe`.
3. Open **Settings → Tools** and download the tools you need. Each one goes into
   its own folder under `tools\`; nothing is taken from `PATH`.

| Tool | Needed for |
|---|---|
| FFmpeg, MKVToolNix | everything (required) |
| eac3to | DTS output (4.03 or newer), reading and converting some audio formats |
| deew + Dolby Encoding Engine | AC-3, E-AC-3 and TrueHD output |
| qaac | AAC output |
| Faster-Whisper-XXL | ad detection and syncing subtitles to speech |
| mpv | video in the editor (still frames without it) |
| MediaInfo, SoX, dee_shim, truehdd | optional extras |

The app also marks eac3to, deew and Dolby Encoding Engine as required, but you can
work without them if you don't need those formats.

Dolby Encoding Engine is proprietary and can't be downloaded by the app. If you
have a licence, choose its folder in **Settings → Tools**.

## Command line

`dubfit.exe` does the same work without the GUI. It keeps everything in a
project file:

```
dubfit new Film.dubfit
dubfit -p Film.dubfit import --base base.mkv --dub dub.mkv
dubfit -p Film.dubfit analyze
dubfit -p Film.dubfit review
dubfit -p Film.dubfit render
dubfit -p Film.dubfit mux
```

`dubfit --help` lists all commands.

## MCP server

The app can be driven by an MCP client such as Claude Code. In the GUI, use
**Settings → Claude connection → Copy connection command**. Without the GUI:

```
claude mcp add dubfit -- C:\path\to\dubfit.exe mcp --stdio
```

Rendering, muxing, overwriting and deleting wait for your approval, unless you
start the server with `--allow-render`.

## Build from source

You need Rust 1.93 or newer (MSVC), the Visual Studio C++ build tools, and
Node.js 22.12 or newer.

```powershell
cd ui
npm ci
npm run build
cd ..
cargo build --release -p cli -p desktop
```

The programs are in `target\release`. `scripts\package.ps1 -Version <version>`
makes the same zip as a release.

Pushing a tag such as `v0.1.0` runs the
[release workflow](.github/workflows/release.yml), which builds the zip and
publishes it. The tag must match the version in `Cargo.toml`.

## Legal

Use Dub Fitter only with media you have the right to use. This repository
contains no film, series or dub material.

## Licence

[GNU AGPL-3.0](LICENSE), with an
[exception for UnRAR](THIRD-PARTY-NOTICES.md#unrar-exception), which the app uses
to unpack one of its tools. Third-party parts keep their own licences: see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
