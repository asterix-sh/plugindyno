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

- `crates/`: the Rust workspace: signals, analysis, reports, the command line, the MCP server and the window
  (drawn with [GPUI](https://github.com/zed-industries/gpui)).
- `host/`: `dyno-host`, a small C++ program built on [JUCE](https://juce.com) that loads one plugin and renders
  audio through it. The Rust side runs one of these per plugin and talks to it over a pipe, so a plugin that
  crashes or hangs takes nothing else with it.
- `fixtures/`: tiny test plugins whose answers are known, used to test the host and the measurements.

## Licence

The Rust crates are licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

`host/` and `fixtures/` link JUCE under its open-source licence and are licensed under the
[GNU AGPL v3](host/LICENSE.md). They are separate programs: the Rust crates only start them and talk to them over
a pipe.
