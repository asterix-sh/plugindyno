# Plugin Dyno

Plugin Dyno measures what an audio plugin really does to sound, the way a dyno measures what an engine really
makes. It loads a VST3 or Audio Unit, puts test signals through it offline, and reports the gain envelope of a
level step, the static curve, frequency and phase response, harmonics and aliasing, latency against what the plugin
reports, null tests and comparisons against a reference plugin.

Every measurement gives numbers with limits, so a fault is flagged rather than only drawn, and pictures of the
same. Everything is driven from a command line with JSON output and from an MCP server, so an agent can run it as
easily as a person can use its window.

Made by [Asterix Audio](https://asterix.sh). Early work: macOS first, Windows later.

## How it is built

- `crates/`: the Rust workspace: signals, analysis, measurements, the command line and the window, a workbench
  built with [GPUI Kit](https://github.com/longbridge/gpui-kit) in colours from
  [OxiMux](https://github.com/nhtera/OxiMux) (see [NOTICE](NOTICE)).
- `host/`: `dyno-host`, a small C++ program built on [JUCE](https://juce.com) that loads one plugin and renders
  audio through it. The Rust side runs one of these per plugin and talks to it over a pipe, so a plugin that
  crashes or hangs takes nothing else with it.
- `host/fixtures/`: tiny test plugins whose answers are known (a gain, a delay, a delay that does not report its
  latency, one that crashes, one that hangs), used to test the host and the measurements.

## Building

On a Mac with Xcode (GPUI needs the full Xcode and its Metal compiler), CMake, Ninja and Rust:

```bash
git submodule update --init --depth 1
cmake -S host -B build/host -G Ninja -DCMAKE_BUILD_TYPE=RelWithDebInfo
ninja -C build/host
cargo test --workspace
```

`dyno measure step <plugin> --ref <plugin>` measures one thing and writes a report folder (`report.json`,
`summary.md`, every figure as SVG and PNG); `dyno run <spec.toml>` runs everything a spec names, with its limits.
Exit codes: 0 passed, 1 a limit failed, 2 could not be measured, 3 a usage error.

`cargo run -p dyno-app` opens the window, measuring the two test compressors to start with. `cargo run -p dyno-cli
-- plugins` lists what is installed, `cargo run -p dyno-cli -- describe vst3:<name>`
describes one, and `cargo run -p dyno-cli -- probe au:<name>` puts a tone through it. Add `--json` for output a
program can read.

## Licence

The Rust crates are licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

`host/` (with its fixtures) links JUCE under its open-source licence and is licensed under the
[GNU AGPL v3](host/LICENSE.md). It builds separate programs: the Rust crates only start them and talk to them over
a pipe.
