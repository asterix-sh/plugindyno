# Plugin Dyno

Asterix Audio's public tool for measuring what a plugin does to sound. The plan, its phases and checklist are in
`~/Development/asterix-sh/.notes/measuring-app-plan.md`: read it first, and tick its steps there as they land.
Local notes and pictures go in `.notes/` here (ignored by git).

**This repository is public.** Never commit keys, tokens, signing or notarisation details, anything from our private
plugins (code, presets, measurement specs and their limits, renders, reports), the vocal clips, third-party plugin
binaries, reports or pictures of commercial plugins, or Plugin Doctor's name, layout or art. Pictures in the read me
show the fixtures, not real products.

## How it fits together

- `host/`: `dyno-host`, C++ on JUCE 9 (`host/libs/JUCE`, the same commit as our plugins), AGPL-3.0. One process
  per plugin; one JSON line per request and answer on its stdin and stdout, audio as planar little-endian floats after
  a line that says `"audio": {"channels", "frames"}` (`host/src/Main.cpp` says it exactly). It hides its own
  symbols, or a plugin's weak JUCE symbols would bind to the helper's and crash (one did). Plugins print to stdout,
  so the helper keeps the real stdout to itself and points descriptor 1 at stderr. A plugin's own JUCE has its own
  message queue on the same run loop, so what a plugin announces through it (a latency change) reaches JUCE's host
  side late and unordered: the helper asks the plugin for its latency itself (`latencyOf`), never JUCE's copy.
- `host/fixtures/`: test plugins with known answers. They are VST3 only and loaded by path, never installed.
- `crates/dyno-host`: starts helpers and talks to them, with a timeout on every command; a crash or hang becomes
  `Error::Crashed` or `Error::TimedOut`. `Plugin::warm_up` waits out plugins that are silent after preparing.
- `crates/dyno-cli`: `dyno`. With `--json`, one JSON document on stdout. Exit codes: 0 done, 1 a limit failed or
  the plugin changed nothing (unless a spec says `passthrough = true`), 2 something could not be measured, 3 a
  usage error. `dyno mcp` serves the tools over MCP on stdio (rmcp); its
  stdout is the protocol's, so nothing else may print there.
- `crates/dyno-plot`: the `Figure` model, scales, ticks, thinning and the SVG drawing, with no GPUI in it, so files
  and the window draw the same thing.
- `crates/dyno-report`: a run's folder: `report.json` (schema `dyno.report/1`), `compact.json` (`dyno.compact/1`),
  `summary.md`, figures as SVG and PNG. Agents read the compact form first (`dyno_measure::compact`: findings,
  numbers, each curve cut to the points that matter, a few KB) and zoom with `curve`; MCP answers compact by default.
  JSON has no NaN or infinity, so they are written as null and read back as NaN (a gain of -inf dB in silence).
- Every measurement is a `dyno_measure::Request` (JSON, `kind` plus settings, all with defaults) giving a
  `Measured` (named, judged numbers and figures). The window, `dyno measure`, `dyno run` and MCP all go through it:
  a new kind needs its module in dyno-measure, its analysis in dyno-analysis, a fixture whose answer is known, and a
  tab in the window.
- `crates/dyno-signal`, `crates/dyno-analysis`, `crates/dyno-measure`: test signals; what came back worked out
  into numbers with limits and verdicts (no plugins or hosts in it, so it is tested on exact signals); and the two
  joined on a loaded plugin.
- `crates/dyno-app`: the window, a workbench in the look of OxiMux and reviu (the user's references, 2026-12-10):
  tools and chains in a sidebar, the measurement's views as tabs, its signal in a bar below, numbers on the right,
  the matching command in the status bar. Built on GPUI Kit (`gpui-kit`, pinned exactly: it breaks on every
  release), whose GPUI is `gpui-pre`, not the official `gpui` crate. Its colours are OxiMux's palettes
  (Apache-2.0, credited in `NOTICE`) registered as the "Plugin Dyno" themes in `themes/plugin-dyno.json`; take
  colours from `cx.theme()`, never fixed values, so light and dark both work. reviu is FSL-1.1, not open source:
  its look may guide us, its code may not be copied here. Each chain keeps its plugin loaded (`session.rs`), so a
  parameter changed is measured again at once. GPUI's sidebar and buttons are reachable through accessibility, so
  the window can be driven by a desktop tool without moving the mouse.
- Build one thing at a time: a Rust build of the workspace with the window is about 10 GB, and three worktrees
  building at once filled this Mac's disk. Worktrees share one build folder (`CARGO_TARGET_DIR`).

Rust is pinned to the toolchain GPUI tracks (`rust-toolchain.toml`).

## Building and checking

```bash
cmake -S host -B build/host -G Ninja -DCMAKE_BUILD_TYPE=RelWithDebInfo && ninja -C build/host
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt
```

`crates/dyno-host/tests/fixtures.rs` needs the helper and the fixtures built. A change to `host/` is checked by those
tests; a change that loads real plugins differently is also tried with `dyno probe` on one of our own plugins (VST3
and AU), a UADx plugin and Auto-Tune Access, which between them found every hosting problem so far.

## Rules

The user's global and the Asterix root `CLAUDE.md` rules apply: Conventional Commits, no AI attribution, no em
dashes, a pull request for each change, comments only for why.
