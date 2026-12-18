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
  latency, a delay that swings, one that crashes, one that hangs, a clean compressor and one with the faults a level
  step shows, a saturator that aliases, a pure second harmonic, a shelf and low-pass filter, a reverb that dies away
  in exactly a second), used to test the host and the measurements.

## Building

On a Mac with Xcode (GPUI needs the full Xcode and its Metal compiler), CMake, Ninja and Rust:

```bash
git submodule update --init --depth 1
cmake -S host -B build/host -G Ninja -DCMAKE_BUILD_TYPE=RelWithDebInfo
ninja -C build/host
cargo test --workspace
```

## What it measures

| Kind | What it shows |
| --- | --- |
| `step` | A level step through a dynamics plugin: the gain envelope's attack and release, overshoot, the release's dip, settling |
| `curve` | The static curve: output against input level, threshold, ratio, knee |
| `timing` | Attack and release across step sizes: how program dependent a compressor is |
| `response` | Magnitude, phase, group delay and impulse response, at one level or several |
| `harmonics` | A tone's spectrum with each harmonic named, THD and THD+N, THD across frequency and level, the harmonics' own responses |
| `aliasing` | Harmonics folded back past Nyquist, over level and frequency, and a sweep's spectrogram |
| `scope` | Waves in and out, and the transfer curve |
| `decay` | Energy decay overall and by octave band, decay times, a waterfall |
| `latency` | The delay measured against the latency reported, across block sizes and rates, and how far it moves (a wander's swing) |
| `null` | What is left after taking away the dry signal, or a second run |
| `speed` | Time per block against the block's length |
| `behaviour` | How it behaves as a host drives it, one judged number each: settings saved in a project heard from the first sample; nothing from before a stop heard after it, and settings changed while stopped applied at once; a switch that acts on its press, saved on, doing nothing until pressed; every parameter thrown end to end making no click; full-scale noise at every parameter's ends staying finite and unflattened; the same level over time at 44.1 and 192 kHz; the host's bypass untouched and as late as the latency reported; and block sizes changing nothing under automation. It reads the plugin's own parameters, so a new one is covered with nothing written; a spec says which switches act on their press (`presses`), which parameters to leave out of which check and why (`skip`), and whether it clips on purpose (`clips`) |

Each measurement also says what it found in plain sentences, worst first: what is past its limit and by how
much, what is close to one, and where the plugin differs most from its reference.

`dyno measure step <plugin> --ref <plugin>` measures one thing and writes a report folder (`report.json`,
`compact.json`, `summary.md`, every figure as SVG and PNG); `dyno run <spec.toml>` runs everything a spec names, with
its limits. A plugin whose output is its input bit for bit fails, as a locked or bypassed one does and its numbers
describe nothing, unless the spec's measurement says `passthrough = true`. Exit codes: 0 passed, 1 a limit failed
or the plugin changed nothing, 2 could not be measured, 3 a usage error.

**For agents, start from the compact form.** A full `report.json` holds every point of every curve (hundreds of KB
for a response); `compact.json`, and `--json --compact` on `dyno measure` and `dyno run`, hold the findings, every
number with its limit and verdict, and each curve cut to the points that matter (third octaves on a frequency axis,
even steps and marked places on others, with its peak and dip): a few KB per measurement. To look closer,
`dyno curve <report> <measurement> <figure> <trace> --from 0.4 --to 0.7 --points 50` gives the measured points of
one curve over a range.

`dyno mcp` serves the same over the Model Context Protocol on stdio: `list_plugins`, `describe_plugin`, `measure`,
`run_spec`, `read_report` and `curve`. Each measurement answers with what it found in sentences (worst first, each
naming its metric), the compact JSON (`detail: "full"` for every point), the report folder it wrote, and the
figures as pictures.
For Claude Code:

```bash
claude mcp add plugin-dyno -- /path/to/plugindyno/target/release/dyno mcp
```

`dyno render <plugin> --in dry.wav --out wet.wav` puts a sound file through a plugin as a DAW bounces it offline:
`--preset <name>` chooses one of its own programs (`dyno describe` lists them), `--set "Ratio=8:1"` sets a
parameter over it, `--bpm` gives the tempo the host reports. The output is a 32-bit float WAV at the input's rate,
lined up with the input (the plugin's latency taken off), with its tail kept until it falls silent (at most the
plugin's own tail or 30 s; `--tail` sets it). It never writes over its input, and an output already there is kept
unless `--overwrite` is given; the file appears only once it is written whole.

Anywhere a plugin goes, a chain goes too (`"vst3:EQ + vst3:Compressor"`, measured as one), and so does outboard
gear through an audio interface: `dyno interfaces` lists them, and `hw:<name>` (or `hw:<name>:out=3,4:in=3,4`)
plays the signals out of two outputs and records them from two inputs, with the loop's round trip measured first
and taken off as its latency.

`cargo run -p dyno-app` opens the window, measuring the two test compressors to start with. Chain A is measured,
chain B is the reference; ⌘K finds a plugin, a tool or an interface to add. In a graph, scroll zooms across, Option
and scroll zooms the height, dragging pans and a double-click shows everything; Fit fits the height to what is
shown and Export writes the picture as SVG and PNG. A number explains itself on hover, and clicking one zooms to
where it was found. ⌘Return measures again, ⌘S saves a report, ⌘1 to ⌘9 pick a tool. Every control has an
accessibility name, so the window can be driven by a desktop agent too. `cargo run -p dyno-cli
-- plugins` lists what is installed, `cargo run -p dyno-cli -- describe vst3:<name>`
describes one, and `cargo run -p dyno-cli -- probe au:<name>` puts a tone through it. Add `--json` for output a
program can read.

## Licence

The Rust crates are licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

`host/` (with its fixtures) links JUCE under its open-source licence and is licensed under the
[GNU AGPL v3](host/LICENSE.md). It builds separate programs: the Rust crates only start them and talk to them over
a pipe.
