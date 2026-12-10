//! The workbench: tools down the left with the plugin chains under them, the measurement in the middle with its
//! signal below, its numbers on the right, and the command that gives the same measurement in the status bar.

use std::path::{Path, PathBuf};

use dyno_analysis::{Limits, Metric, StepAnalysis, Verdict};
use dyno_host::{Parameter, Plugin, find_helper};
use dyno_plot::Scale;
use dyno_signal::Step;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, TitleBar, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, Entity, FontWeight, Hsla, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div, prelude::*, px,
};

use crate::plot::{Fault, LimitLine, PlotData, PlotView, Series, Units};
use crate::theme;

const RATE: f64 = 48000.0;
const BLOCK: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Response,
    Harmonics,
    Aliasing,
    Dynamics,
    Scope,
    Decay,
    Latency,
    Null,
    Speed,
}

impl Tool {
    const ALL: [Tool; 9] = [
        Tool::Response,
        Tool::Harmonics,
        Tool::Aliasing,
        Tool::Dynamics,
        Tool::Scope,
        Tool::Decay,
        Tool::Latency,
        Tool::Null,
        Tool::Speed,
    ];

    fn name(self) -> &'static str {
        match self {
            Tool::Response => "Response",
            Tool::Harmonics => "Harmonics",
            Tool::Aliasing => "Aliasing",
            Tool::Dynamics => "Dynamics",
            Tool::Scope => "Scope",
            Tool::Decay => "Decay",
            Tool::Latency => "Latency",
            Tool::Null => "Null",
            Tool::Speed => "Speed",
        }
    }

    fn icon(self) -> Lucide {
        match self {
            Tool::Response => Lucide::ChartSpline,
            Tool::Harmonics => Lucide::ChartColumn,
            Tool::Aliasing => Lucide::AudioLines,
            Tool::Dynamics => Lucide::Gauge,
            Tool::Scope => Lucide::AudioWaveform,
            Tool::Decay => Lucide::Activity,
            Tool::Latency => Lucide::Timer,
            Tool::Null => Lucide::CircleSlash,
            Tool::Speed => Lucide::Cpu,
        }
    }

    /// The tool's views, and the step of the plan that builds each one not built yet.
    fn views(self) -> &'static [(&'static str, Option<&'static str>)] {
        match self {
            Tool::Response => &[
                ("Magnitude", Some("4.1")),
                ("Phase", Some("4.1")),
                ("Impulse", Some("4.1")),
            ],
            Tool::Harmonics => &[
                ("Spectrum", Some("4.2")),
                ("Against frequency", Some("4.2")),
                ("Against level", Some("4.2")),
            ],
            Tool::Aliasing => &[("Spectrogram", Some("4.3")), ("Map", Some("4.3"))],
            Tool::Dynamics => &[
                ("Level step", None),
                ("Static curve", Some("3.5")),
                ("Attack and release", Some("3.5")),
            ],
            Tool::Scope => &[("Waves", Some("4.4")), ("X against Y", Some("4.4"))],
            Tool::Decay => &[("Energy decay", Some("4.7")), ("Waterfall", Some("4.7"))],
            Tool::Latency => &[("Measured", Some("4.5")), ("Block sizes", Some("4.5"))],
            Tool::Null => &[("Residue", Some("4.6"))],
            Tool::Speed => &[("Per block", Some("4.8"))],
        }
    }
}

struct Slot {
    name: SharedString,
    format: SharedString,
    path: PathBuf,
}

struct Chain {
    tag: &'static str,
    role: &'static str,
    plugins: Vec<Slot>,
}

/// A's colour (the plugin under test) and B's (the reference), from the theme so both read in light and dark.
fn chain_colour(index: usize, cx: &gpui_kit::App) -> Hsla {
    if index == 0 {
        cx.theme().info
    } else {
        cx.theme().muted_foreground
    }
}

fn with_alpha(mut c: Hsla, a: f32) -> Hsla {
    c.a = a;
    c
}

struct Outcome {
    a: StepAnalysis,
    b: Option<StepAnalysis>,
    parameters: Vec<Parameter>,
}

enum State {
    Idle,
    Running,
    Done(Box<Outcome>),
    Failed(String),
}

pub struct Workbench {
    tool: Tool,
    view: usize,
    side_tab: usize,
    chains: [Chain; 2],
    step: Step,
    state: State,
    plot: Entity<PlotView>,
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, window, cx| theme::follow_system(window, cx))
            .detach();

        let fixture = |name: &str| {
            let built =
                Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../build/host/fixtures/{name}_artefacts"));
            ["Release", "RelWithDebInfo", "Debug"]
                .iter()
                .map(|c| built.join(c).join("VST3").join(format!("{name}.vst3")))
                .find(|p| p.exists())
                .map(|path| Slot {
                    name: name.into(),
                    format: "VST3".into(),
                    path,
                })
        };

        let mut this = Self {
            tool: Tool::Dynamics,
            view: 0,
            side_tab: 0,
            chains: [
                Chain {
                    tag: "A",
                    role: "Under test",
                    plugins: fixture("DynoCompFaulty").into_iter().collect(),
                },
                Chain {
                    tag: "B",
                    role: "Reference",
                    plugins: fixture("DynoComp").into_iter().collect(),
                },
            ],
            step: Step::default(),
            state: State::Idle,
            plot: cx.new(|_| PlotView::new()),
        };
        this.measure(cx);
        this
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.chains[0].plugins.first().map(|s| s.path.clone()) else {
            self.state = State::Idle;
            return;
        };
        let b = self.chains[1].plugins.first().map(|s| s.path.clone());
        let step = self.step;
        self.state = State::Running;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { run(&a, b.as_deref(), &step) }).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(outcome) => {
                        let colours = [chain_colour(0, cx), chain_colour(1, cx)];
                        let data = picture(&outcome, &this.chains, colours);
                        this.plot.update(cx, |plot, cx| plot.set(data, cx));
                        this.state = State::Done(Box::new(outcome));
                    }
                    Err(e) => this.state = State::Failed(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn command(&self) -> String {
        let name = |chain: &Chain| chain.plugins.first().map(|s| format!("vst3:{}", s.name));
        match (name(&self.chains[0]), name(&self.chains[1])) {
            (Some(a), Some(b)) => format!("dyno measure step {a} --ref {b} --json"),
            (Some(a), None) => format!("dyno measure step {a} --json"),
            _ => "dyno plugins".into(),
        }
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let search = h_flex()
            .w(px(420.0))
            .h(px(24.0))
            .px_2()
            .gap_2()
            .rounded(px(6.0))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::Search).xsmall())
            .child(div().flex_1().child("Search plugins, tools and commands"))
            .child("⌘K");

        TitleBar::new().child(
            h_flex()
                .w_full()
                .pr_2()
                .justify_between()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Plugin Dyno"))
                .child(search)
                .child(
                    h_flex()
                        .gap_1()
                        .child(Button::new("left").ghost().xsmall().icon(Icon::new(Lucide::PanelLeft)))
                        .child(
                            Button::new("right")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(Lucide::PanelRight)),
                        ),
                ),
        )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fault = cx.theme().warning;
        let tools = SidebarMenu::new().children(Tool::ALL.iter().map(|&tool| {
            let failing = tool == Tool::Dynamics && self.faults() > 0;
            SidebarMenuItem::new(tool.name())
                .icon(Icon::new(tool.icon()))
                .active(self.tool == tool)
                .suffix(move |_, _| div().when(failing, |d| d.size(px(6.0)).rounded_full().bg(fault)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tool = tool;
                    this.view = 0;
                    cx.notify();
                }))
        }));

        let chains = SidebarMenu::new().children(self.chains.iter().enumerate().map(|(index, chain)| {
            let colour_of = chain_colour(index, cx);
            let tag = chain.tag;
            SidebarMenuItem::new(format!("{}  {}", chain.tag, chain.role))
                .icon(Icon::new(Lucide::Layers).text_color(colour_of))
                .default_open(true)
                .click_to_open(true)
                .suffix(move |_, cx| div().text_xs().text_color(cx.theme().muted_foreground).child(tag))
                .children(chain.plugins.iter().map(|slot| {
                    let format = slot.format.clone();
                    SidebarMenuItem::new(slot.name.clone()).suffix(move |_, cx| {
                        div()
                            .px_1()
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(cx.theme().border)
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format.clone())
                    })
                }))
        }));

        Sidebar::new("sidebar")
            .w(px(232.0))
            .child(SidebarGroup::new("Tools").child(tools))
            .child(SidebarGroup::new("Chains").child(chains))
            .footer(
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(
                        Button::new("add")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label("Add plugin"),
                    )
                    .child(
                        Button::new("settings")
                            .ghost()
                            .small()
                            .icon(Icon::new(Lucide::Settings)),
                    ),
            )
    }

    fn centre(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let views = self.tool.views();
        let selected = self.view.min(views.len() - 1);
        let tabs = TabBar::new("views")
            .underline()
            .selected_index(selected)
            .children(views.iter().enumerate().map(|(i, (name, _))| {
                Tab::new().label(*name).on_click(cx.listener(move |this, _, _, cx| {
                    this.view = i;
                    cx.notify();
                }))
            }));

        let body: AnyElement = match (self.tool, views[selected].1, &self.state) {
            (_, Some(step), _) => empty(
                Icon::new(self.tool.icon()),
                format!("{} is not built yet", views[selected].0),
                format!("It comes with step {step} of the plan."),
                cx,
            ),
            (_, None, State::Done(_)) => div().size_full().child(self.plot.clone()).into_any_element(),
            (_, None, State::Running) => empty(Icon::new(Lucide::Gauge), "Measuring…".into(), self.command(), cx),
            (_, None, State::Failed(e)) => empty(
                Icon::new(Lucide::CircleAlert),
                "Could not measure".into(),
                e.clone(),
                cx,
            ),
            (_, None, State::Idle) => empty(
                Icon::new(IconName::Plus),
                "Add a plugin to chain A".into(),
                "Build the test plugins (ninja -C build/host) to start with two compressors.".into(),
                cx,
            ),
        };

        let _ = window;
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(h_flex().px_3().border_b_1().border_color(cx.theme().border).child(tabs))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .child(self.legend(cx))
                    .child(div().flex_1().min_h_0().child(body)),
            )
            .child(self.signal_bar(cx))
    }

    fn legend(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_4()
            .pb_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .children(self.chains.iter().enumerate().filter_map(|(index, chain)| {
                let slot = chain.plugins.first()?;
                Some(
                    h_flex()
                        .gap_2()
                        .child(div().w(px(14.0)).h(px(2.0)).bg(chain_colour(index, cx)))
                        .child(format!("{}  {}", chain.tag, slot.name)),
                )
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(px(7.0)).rounded_full().bg(cx.theme().warning))
                    .child("outside its limit"),
            )
    }

    fn signal_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let chip =
            |id: &'static str, label: String| Button::new(id).ghost().small().label(label).icon(IconName::ChevronDown);
        let s = &self.step;
        div().px_3().pb_3().child(
            h_flex()
                .gap_1()
                .p_1()
                .rounded(px(10.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().sidebar)
                .child(chip("tone", format!("{} Hz", s.frequency)))
                .child(chip("levels", format!("{} → {} dBFS", s.low_db, s.high_db)))
                .child(chip("hold", format!("Hold {} s", s.hold)))
                .child(chip("after", format!("After {} s", s.after)))
                .child(div().flex_1())
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .px_2()
                        .child("48 kHz · 512 samples · offline"),
                )
                .child(
                    Button::new("measure")
                        .primary()
                        .small()
                        .icon(Icon::new(Lucide::Play))
                        .label("Measure")
                        .loading(matches!(self.state, State::Running))
                        .on_click(cx.listener(|this, _, _, cx| this.measure(cx))),
                ),
        )
    }

    fn faults(&self) -> usize {
        match &self.state {
            State::Done(o) => o.a.metrics.iter().filter(|m| m.verdict == Verdict::Fail).count(),
            _ => 0,
        }
    }

    fn numbers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = TabBar::new("side")
            .underline()
            .selected_index(self.side_tab)
            .child(Tab::new().label("Numbers").on_click(cx.listener(|this, _, _, cx| {
                this.side_tab = 0;
                cx.notify();
            })))
            .child(Tab::new().label("Parameters").on_click(cx.listener(|this, _, _, cx| {
                this.side_tab = 1;
                cx.notify();
            })));

        let body: AnyElement = match (&self.state, self.side_tab) {
            (State::Done(o), 0) => self.metric_list(o, cx).into_any_element(),
            (State::Done(o), _) => parameter_list(&o.parameters, cx).into_any_element(),
            _ => div()
                .p_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Nothing measured yet.")
                .into_any_element(),
        };

        v_flex()
            .w(px(312.0))
            .h_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .child(h_flex().px_3().border_b_1().border_color(cx.theme().border).child(tabs))
            .child(div().id("numbers").flex_1().overflow_y_scroll().child(body))
    }

    fn metric_list(&self, o: &Outcome, cx: &mut Context<Self>) -> impl IntoElement {
        let faults = o.a.metrics.iter().filter(|m| m.verdict == Verdict::Fail).count();
        let b_faults =
            o.b.as_ref()
                .map(|b| b.metrics.iter().filter(|m| m.verdict == Verdict::Fail).count());

        let summary = if faults > 0 {
            v_flex()
                .m_3()
                .p_3()
                .gap_1()
                .rounded(px(8.0))
                .border_1()
                .border_color(with_alpha(cx.theme().warning, 0.4))
                .bg(with_alpha(cx.theme().warning, 0.08))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().warning)
                        .child(format!("A fails {faults} of its limits")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(match b_faults {
                            Some(0) => "B, the reference, passes all of its own.",
                            Some(_) => "B, the reference, fails some of its own too.",
                            None => "No reference to compare with.",
                        }),
                )
        } else {
            v_flex()
                .m_3()
                .p_3()
                .rounded(px(8.0))
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("A passes all of its limits"),
                )
        };

        let b_value = |id: &str| {
            o.b.as_ref()
                .and_then(|b| b.metrics.iter().find(|m| m.id == id))
                .map(|m| m.value)
        };
        let mut sections: Vec<(&str, Vec<&Metric>)> = vec![
            ("Failed", vec![]),
            ("Near its limit", vec![]),
            ("Passed", vec![]),
            ("Measured", vec![]),
        ];
        for m in &o.a.metrics {
            let i = match m.verdict {
                Verdict::Fail => 0,
                Verdict::Near => 1,
                Verdict::Pass => 2,
                Verdict::Info => 3,
            };
            sections[i].1.push(m);
        }

        v_flex()
            .pb_3()
            .child(summary)
            .children(
                sections
                    .into_iter()
                    .filter(|(_, ms)| !ms.is_empty())
                    .map(|(title, ms)| {
                        v_flex()
                            .child(
                                h_flex()
                                    .px_3()
                                    .pt_3()
                                    .pb_1()
                                    .gap_2()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(Icon::new(IconName::ChevronDown).xsmall())
                                    .child(title.to_uppercase())
                                    .child(ms.len().to_string()),
                            )
                            .children(ms.into_iter().map(|m| {
                                let (fault, hover, quiet) =
                                    (cx.theme().warning, cx.theme().accent, cx.theme().muted_foreground);
                                let fail = m.verdict == Verdict::Fail;
                                let limit = m
                                    .limit
                                    .as_ref()
                                    .and_then(|l| l.max)
                                    .map(|max| format!("≤ {max:.1}"))
                                    .unwrap_or_default();
                                h_flex()
                                    .px_3()
                                    .py(px(3.0))
                                    .gap_2()
                                    .text_xs()
                                    .hover(move |s| s.bg(hover))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .when(fail, |d| d.text_color(fault))
                                            .child(friendly(&m.id).to_string()),
                                    )
                                    .child(
                                        div()
                                            .w(px(64.0))
                                            .text_right()
                                            .text_color(if fail { fault } else { cx.theme().foreground })
                                            .child(value(m.value, &m.unit)),
                                    )
                                    .child(
                                        div()
                                            .w(px(64.0))
                                            .text_right()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(b_value(&m.id).map(|v| value(v, &m.unit)).unwrap_or_default()),
                                    )
                                    .child(div().w(px(36.0)).text_right().text_color(quiet).child(limit))
                            }))
                    }),
            )
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = match &self.state {
            State::Idle => "Nothing to measure".to_string(),
            State::Running => "Measuring".to_string(),
            State::Done(_) => match self.faults() {
                0 => "A passes".to_string(),
                n => format!("A: {n} faults"),
            },
            State::Failed(_) => "Could not measure".to_string(),
        };
        StatusBar::new()
            .left(
                h_flex()
                    .gap_3()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Plugin Dyno {}", env!("CARGO_PKG_VERSION")))
                    .child(state),
            )
            .right(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().font_family("Menlo").child(self.command()))
                    .child(
                        Button::new("copy")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(Lucide::Copy))
                            .tooltip("Copy as command"),
                    ),
            )
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(cx))
                    .child(self.centre(window, cx))
                    .child(self.numbers(cx)),
            )
            .child(self.status_bar(cx))
    }
}

fn empty(icon: Icon, title: String, detail: String, cx: &mut Context<Workbench>) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .child(icon.large().text_color(cx.theme().muted_foreground))
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(detail))
        .into_any_element()
}

fn parameter_list(parameters: &[Parameter], cx: &mut Context<Workbench>) -> impl IntoElement {
    v_flex().py_2().children(parameters.iter().map(|p| {
        h_flex()
            .px_3()
            .py(px(4.0))
            .text_xs()
            .child(div().flex_1().child(p.name.clone()))
            .child(div().text_color(cx.theme().muted_foreground).child(p.text.clone()))
    }))
}

fn value(v: f64, unit: &str) -> String {
    let digits = if unit.is_empty() || v.abs() >= 100.0 { 0 } else { 1 };
    if unit.is_empty() {
        format!("{v:.digits$}")
    } else {
        format!("{v:.digits$} {unit}")
    }
}

fn friendly(id: &str) -> &str {
    match id {
        "attack.change_db" => "Reduction",
        "release.change_db" => "Release, how far back",
        "release.recovery_db" => "Comes back to",
        "attack.time_ms" => "Attack, 63 %",
        "attack.rise_ms" => "Attack, 10 to 90 %",
        "attack.overshoot_db" => "Attack overshoot",
        "attack.settle_ms" => "Attack settles in",
        "attack.reversals" => "Attack reversals",
        "release.time_ms" => "Release, 63 %",
        "release.rise_ms" => "Release, 10 to 90 %",
        "release.overshoot_db" => "Release overshoot",
        "release.undershoot_db" => "Release dip",
        "release.settle_ms" => "Release settles in",
        "release.reversals" => "Release reversals",
        other => other,
    }
}

/// Loads A (and B), measures the level step through each, and reads A's parameters.
fn run(a: &Path, b: Option<&Path>, step: &Step) -> Result<Outcome, String> {
    let helper = find_helper().ok_or("dyno-host is not built: run ninja -C build/host")?;
    let one = |path: &Path| -> Result<(StepAnalysis, Vec<Parameter>), String> {
        let mut plugin = Plugin::load(&helper, &path.display().to_string(), RATE, BLOCK).map_err(|e| e.to_string())?;
        plugin.prepare(RATE, BLOCK, 2, false).map_err(|e| e.to_string())?;
        plugin.warm_up().map_err(|e| e.to_string())?;
        let (_, parameters) = plugin.describe().map_err(|e| e.to_string())?;
        let analysis = dyno_measure::step(&mut plugin, step, RATE, &Limits::new()).map_err(|e| e.to_string())?;
        Ok((analysis, parameters))
    };
    let (a, parameters) = one(a)?;
    let b = b.map(one).transpose()?.map(|(analysis, _)| analysis);
    Ok(Outcome { a, b, parameters })
}

/// The gain envelopes, A's limits and A's faults, as a plot.
fn picture(o: &Outcome, chains: &[Chain; 2], colours: [Hsla; 2]) -> PlotData {
    let series = |a: &StepAnalysis, chain: &Chain, colour: Hsla, width: f32| {
        let xs = (0..a.envelope.len())
            .map(|i| a.envelope_start + i as f64 * a.envelope_step)
            .collect();
        let name = chain.plugins.first().map_or(chain.tag.into(), |s| s.name.clone());
        Series {
            name,
            colour,
            width,
            xs,
            ys: a.envelope.clone(),
        }
    };

    let a = &o.a;
    let mut all = vec![series(a, &chains[0], colours[0], 2.0)];
    if let Some(b) = &o.b {
        all.push(series(b, &chains[1], colours[1], 1.5));
    }

    let low = a
        .envelope
        .iter()
        .chain(o.b.iter().flat_map(|b| b.envelope.iter()))
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0, f64::min);
    let end = a.envelope.len() as f64 * a.envelope_step;
    let envelope_at = |t: f64| {
        a.envelope
            .get(((t - a.envelope_start) / a.envelope_step).round() as usize)
            .copied()
            .unwrap_or(f64::NAN)
    };
    let metric = |id: &str| a.metrics.iter().find(|m| m.id == id);

    let mut limits = Vec::new();
    let attack_sign = (a.hold_db - a.before_db).signum();
    if let Some(max) = metric("attack.overshoot_db").and_then(|m| m.limit.as_ref()?.max) {
        limits.push(LimitLine {
            y: a.hold_db + attack_sign * max,
            from: a.up,
            to: a.down,
        });
    }
    if let Some(max) = metric("release.undershoot_db").and_then(|m| m.limit.as_ref()?.max) {
        limits.push(LimitLine {
            y: a.hold_db + attack_sign * max,
            from: a.down,
            to: end,
        });
    }

    let faults = a
        .metrics
        .iter()
        .filter(|m| m.verdict == Verdict::Fail)
        .filter_map(|m| {
            let at = m.at?;
            let limit = m
                .limit
                .as_ref()
                .and_then(|l| l.max)
                .map(|l| format!(", limit {l:.1}"))
                .unwrap_or_default();
            Some(Fault {
                x: at,
                y: envelope_at(at),
                label: format!("{} {:.1} {}{limit}", friendly(&m.id), m.value, m.unit).into(),
            })
        })
        .collect();

    PlotData {
        series: all,
        limits,
        faults,
        x: Scale::Linear { min: 0.0, max: end },
        view: Scale::Linear {
            min: (a.up - 0.1).max(0.0),
            max: (a.down + 0.45).min(end),
        },
        y: Scale::Linear {
            min: (low - 3.0).floor(),
            max: 3.0,
        },
        x_units: Units::Seconds,
        y_unit: "dB",
    }
}
