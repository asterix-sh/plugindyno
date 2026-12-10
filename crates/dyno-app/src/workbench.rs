//! The workbench: tools down the left with the plugin chains under them, the measurement in the middle with its
//! signal below, its numbers on the right, and the command that gives the same measurement in the status bar.
//! Everything shown comes from a [`Measured`], so a new kind of measurement needs no code here beyond its tab.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use dyno_analysis::{Limits, Metric, Verdict};
use dyno_host::{Parameter, Plugin, find_helper};
use dyno_measure::{Measured, Request, compare, measure};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Sizable, TitleBar, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, prelude::*, px,
};

use crate::plot::{PlotView, role_colour};
use crate::theme;

const RATE: f64 = 48000.0;
const BLOCK: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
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

/// A tab in a tool: a measurement it runs, or one still to be built, with the step of the plan that builds it.
enum TabKind {
    Runs(Request),
    Coming(&'static str, &'static str),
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

    fn tabs(self) -> Vec<TabKind> {
        use TabKind::*;
        match self {
            Tool::Response => vec![Coming("Response", "4.1")],
            Tool::Harmonics => vec![Coming("Harmonics", "4.2")],
            Tool::Aliasing => vec![Coming("Aliasing", "4.3")],
            Tool::Dynamics => vec![
                Runs(Request::Step(Default::default())),
                Coming("Static curve", "3.5"),
                Coming("Attack and release", "3.5"),
            ],
            Tool::Scope => vec![Coming("Scope", "4.4")],
            Tool::Decay => vec![Coming("Decay", "4.7")],
            Tool::Latency => vec![Coming("Latency", "4.5")],
            Tool::Null => vec![Coming("Null", "4.6")],
            Tool::Speed => vec![Coming("Speed", "4.8")],
        }
    }
}

impl TabKind {
    fn title(&self) -> &str {
        match self {
            TabKind::Runs(r) => r.title(),
            TabKind::Coming(title, _) => title,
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

enum State {
    Running,
    Done(Box<Measured>),
    Failed(String),
}

pub struct Workbench {
    tool: Tool,
    tab: HashMap<Tool, usize>,
    figure: usize,
    side_tab: usize,
    chains: [Chain; 2],
    results: HashMap<&'static str, State>,
    parameters: Vec<Parameter>,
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
            tab: HashMap::new(),
            figure: 0,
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
            results: HashMap::new(),
            parameters: Vec::new(),
            plot: cx.new(|_| PlotView::new()),
        };
        this.open_current(cx);
        this
    }

    fn current_tab(&self) -> TabKind {
        let mut tabs = self.tool.tabs();
        let i = self.tab.get(&self.tool).copied().unwrap_or(0).min(tabs.len() - 1);
        tabs.swap_remove(i)
    }

    fn current_request(&self) -> Option<Request> {
        match self.current_tab() {
            TabKind::Runs(request) => Some(request),
            TabKind::Coming(..) => None,
        }
    }

    /// Shows what the current tab measured, measuring it first if it has not been.
    fn open_current(&mut self, cx: &mut Context<Self>) {
        self.figure = 0;
        let Some(request) = self.current_request() else { return };
        match self.results.get(request.kind()) {
            Some(State::Done(measured)) => {
                let figure = measured.figures.first().cloned();
                if let Some(figure) = figure {
                    self.plot.update(cx, |plot, cx| plot.set(figure, cx));
                }
            }
            Some(State::Running) => {}
            _ => self.measure(request, cx),
        }
        cx.notify();
    }

    fn measure(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some(a) = self.chains[0]
            .plugins
            .first()
            .map(|s| (s.name.to_string(), s.path.clone()))
        else {
            return;
        };
        let b = self.chains[1]
            .plugins
            .first()
            .map(|s| (s.name.to_string(), s.path.clone()));
        let kind = request.kind();
        self.results.insert(kind, State::Running);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { run(&a, b.as_ref(), &request) }).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok((measured, parameters)) => {
                        this.parameters = parameters;
                        let shown = this.current_request().is_some_and(|r| r.kind() == kind);
                        if shown && let Some(figure) = measured.figures.get(this.figure).cloned() {
                            this.plot.update(cx, |plot, cx| plot.set(figure, cx));
                        }
                        this.results.insert(kind, State::Done(Box::new(measured)));
                    }
                    Err(e) => {
                        this.results.insert(kind, State::Failed(e));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn measured(&self) -> Option<&Measured> {
        match self.results.get(self.current_request()?.kind())? {
            State::Done(m) => Some(m),
            _ => None,
        }
    }

    fn failing(&self, tool: Tool) -> bool {
        tool.tabs().iter().any(|t| match t {
            TabKind::Runs(r) => matches!(self.results.get(r.kind()), Some(State::Done(m)) if m.failures() > 0),
            TabKind::Coming(..) => false,
        })
    }

    fn command(&self) -> String {
        let name = |chain: &Chain| chain.plugins.first().map(|s| format!("vst3:{}", s.name));
        let Some(request) = self.current_request() else {
            return "dyno plugins".into();
        };
        match (name(&self.chains[0]), name(&self.chains[1])) {
            (Some(a), Some(b)) => format!("dyno measure {} {a} --ref {b} --json", request.kind()),
            (Some(a), None) => format!("dyno measure {} {a} --json", request.kind()),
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
            let failing = self.failing(tool);
            SidebarMenuItem::new(tool.name())
                .icon(Icon::new(tool.icon()))
                .active(self.tool == tool)
                .suffix(move |_, _| div().when(failing, |d| d.size(px(6.0)).rounded_full().bg(fault)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tool = tool;
                    this.open_current(cx);
                }))
        }));

        let chains = SidebarMenu::new().children(self.chains.iter().enumerate().map(|(index, chain)| {
            let colour = chain_colour(index, cx);
            let tag = chain.tag;
            SidebarMenuItem::new(format!("{}  {}", chain.tag, chain.role))
                .icon(Icon::new(Lucide::Layers).text_color(colour))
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

    fn centre(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.tool.tabs();
        let selected = self.tab.get(&self.tool).copied().unwrap_or(0).min(tabs.len() - 1);
        let tool = self.tool;
        let bar = TabBar::new("tabs")
            .underline()
            .selected_index(selected)
            .children(tabs.iter().enumerate().map(|(i, t)| {
                Tab::new()
                    .label(t.title().to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab.insert(tool, i);
                        this.open_current(cx);
                    }))
            }));

        let body: AnyElement = match &tabs[selected] {
            TabKind::Coming(title, step) => empty(
                Icon::new(self.tool.icon()),
                format!("{title} is not built yet"),
                format!("It comes with step {step} of the plan."),
                cx,
            ),
            TabKind::Runs(request) => match (self.chains[0].plugins.is_empty(), self.results.get(request.kind())) {
                (true, _) => empty(
                    Icon::new(IconName::Plus),
                    "Add a plugin to chain A".into(),
                    "Build the test plugins (ninja -C build/host) to start with two compressors.".into(),
                    cx,
                ),
                (_, Some(State::Done(_))) => div().size_full().child(self.plot.clone()).into_any_element(),
                (_, Some(State::Failed(e))) => empty(
                    Icon::new(Lucide::CircleAlert),
                    "Could not measure".into(),
                    e.clone(),
                    cx,
                ),
                _ => empty(Icon::new(self.tool.icon()), "Measuring…".into(), self.command(), cx),
            },
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(h_flex().px_3().border_b_1().border_color(cx.theme().border).child(bar))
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
        let figures = self
            .measured()
            .map(|m| m.figures.iter().map(|f| f.title.clone()).collect::<Vec<_>>())
            .unwrap_or_default();
        let switch = (figures.len() > 1).then(|| {
            TabBar::new("figures")
                .segmented()
                .small()
                .selected_index(self.figure)
                .children(figures.iter().enumerate().map(|(i, title)| {
                    Tab::new()
                        .label(title.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.figure = i;
                            let figure = this.measured().and_then(|m| m.figures.get(i).cloned());
                            if let Some(figure) = figure {
                                this.plot.update(cx, |plot, cx| plot.set(figure, cx));
                            }
                            cx.notify();
                        }))
                }))
        });

        h_flex()
            .gap_4()
            .pb_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .children(switch)
            .child(div().flex_1())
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
        let request = self.current_request();
        let running = request
            .as_ref()
            .is_some_and(|r| matches!(self.results.get(r.kind()), Some(State::Running)));
        let chips = request.as_ref().map(settings_chips).unwrap_or_default();

        div().px_3().pb_3().child(
            h_flex()
                .gap_1()
                .p_1()
                .rounded(px(10.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().sidebar)
                .children(chips.into_iter().enumerate().map(|(i, chip)| {
                    Button::new(SharedString::from(format!("chip-{i}")))
                        .ghost()
                        .small()
                        .label(chip)
                }))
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
                        .loading(running)
                        .disabled(request.is_none())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(request) = this.current_request() {
                                this.measure(request, cx);
                            }
                        })),
                ),
        )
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

        let body: AnyElement = match (self.measured(), self.side_tab) {
            (Some(m), 0) => metric_list(m, cx).into_any_element(),
            (_, 1) if !self.parameters.is_empty() => parameter_list(&self.parameters, cx).into_any_element(),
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

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = match self.current_request().and_then(|r| self.results.get(r.kind())) {
            None => "Nothing measured".to_string(),
            Some(State::Running) => "Measuring".to_string(),
            Some(State::Done(m)) => match m.failures() {
                0 => "A passes".to_string(),
                1 => "A: 1 fault".to_string(),
                n => format!("A: {n} faults"),
            },
            Some(State::Failed(_)) => "Could not measure".to_string(),
        };
        let command = self.command();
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
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(command.clone()),
                    )
                    .child(
                        Button::new("copy")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(Lucide::Copy))
                            .tooltip("Copy as command")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(command.clone()))
                            }),
                    ),
            )
    }
}

impl Render for Workbench {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .child(self.centre(cx))
                    .child(self.numbers(cx)),
            )
            .child(self.status_bar(cx))
    }
}

/// A's colour (the plugin under test) and B's (the reference), as the plot draws them.
fn chain_colour(index: usize, cx: &App) -> Hsla {
    role_colour(
        if index == 0 {
            dyno_plot::Role::Plugin
        } else {
            dyno_plot::Role::Reference
        },
        0,
        cx.theme(),
    )
}

fn with_alpha(mut c: Hsla, a: f32) -> Hsla {
    c.a = a;
    c
}

/// A request's settings as short chips: "frequency 1000", "low db -30".
fn settings_chips(request: &Request) -> Vec<String> {
    let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(request) else {
        return vec![];
    };
    fields
        .into_iter()
        .filter(|(k, _)| k != "kind")
        .map(|(k, v)| {
            let value = match v {
                serde_json::Value::Number(n) => n.as_f64().map_or(n.to_string(), |f| format!("{f}")),
                other => other.to_string().trim_matches('"').to_owned(),
            };
            format!("{} {value}", k.replace('_', " "))
        })
        .collect()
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

fn metric_list(o: &Measured, cx: &mut Context<Workbench>) -> impl IntoElement {
    let faults = o.failures();
    let warning = cx.theme().warning;
    let summary = if faults > 0 {
        v_flex()
            .m_3()
            .p_3()
            .gap_1()
            .rounded(px(8.0))
            .border_1()
            .border_color(with_alpha(warning, 0.4))
            .bg(with_alpha(warning, 0.08))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(warning)
                    .child(match faults {
                        1 => "A fails 1 of its limits".to_string(),
                        n => format!("A fails {n} of its limits"),
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(match &o.reference {
                        Some(b) => format!("Beside {b}, the reference."),
                        None => "No reference to compare with.".into(),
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

    let mut sections: Vec<(&str, Vec<&Metric>)> = vec![
        ("Failed", vec![]),
        ("Near its limit", vec![]),
        ("Passed", vec![]),
        ("Measured", vec![]),
    ];
    for m in &o.metrics {
        let i = match m.verdict {
            Verdict::Fail => 0,
            Verdict::Near => 1,
            Verdict::Pass => 2,
            Verdict::Info => 3,
        };
        sections[i].1.push(m);
    }

    v_flex().pb_3().child(summary).children(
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
                        let (hover, quiet, ink) =
                            (cx.theme().accent, cx.theme().muted_foreground, cx.theme().foreground);
                        let fail = m.verdict == Verdict::Fail;
                        let limit = m.limit.as_ref().map(limit_text).unwrap_or_default();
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
                                    .when(fail, |d| d.text_color(warning))
                                    .child(m.name.clone()),
                            )
                            .child(
                                div()
                                    .w(px(64.0))
                                    .text_right()
                                    .text_color(if fail { warning } else { ink })
                                    .child(value(m.value, &m.unit)),
                            )
                            .child(
                                div()
                                    .w(px(64.0))
                                    .text_right()
                                    .text_color(quiet)
                                    .child(m.reference.map(|v| value(v, &m.unit)).unwrap_or_default()),
                            )
                            .child(div().w(px(40.0)).text_right().text_color(quiet).child(limit))
                    }))
            }),
    )
}

fn limit_text(l: &dyno_analysis::Limit) -> String {
    match (l.min, l.max) {
        (Some(lo), Some(hi)) => format!("{lo:.1}–{hi:.1}"),
        (None, Some(hi)) => format!("≤ {hi:.1}"),
        (Some(lo), None) => format!("≥ {lo:.1}"),
        (None, None) => String::new(),
    }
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

/// Loads A (and B), runs the measurement on each, lays B over A, and reads A's parameters.
fn run(
    a: &(String, PathBuf),
    b: Option<&(String, PathBuf)>,
    request: &Request,
) -> Result<(Measured, Vec<Parameter>), String> {
    let helper = find_helper().ok_or("dyno-host is not built: run ninja -C build/host")?;
    let one = |(name, path): &(String, PathBuf)| -> Result<(Measured, Vec<Parameter>), String> {
        let mut plugin = Plugin::load(&helper, &path.display().to_string(), RATE, BLOCK).map_err(|e| e.to_string())?;
        plugin.prepare(RATE, BLOCK, 2, false).map_err(|e| e.to_string())?;
        plugin.warm_up().map_err(|e| e.to_string())?;
        let (_, parameters) = plugin.describe().map_err(|e| e.to_string())?;
        let measured = measure(&mut plugin, name, request, RATE, &Limits::new()).map_err(|e| e.to_string())?;
        Ok((measured, parameters))
    };
    let (measured, parameters) = one(a)?;
    let measured = match b.map(one).transpose()? {
        Some((reference, _)) => compare(measured, &reference),
        None => measured,
    };
    Ok((measured, parameters))
}
