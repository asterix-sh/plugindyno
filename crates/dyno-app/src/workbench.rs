//! The workbench: tools down the left with the plugin chains under them, the measurement in the middle with its
//! signal below, its numbers or the plugin's parameters on the right, and the command that gives the same
//! measurement in the status bar. Everything measured comes back as a [`Measured`], so a new kind of measurement
//! needs no code here beyond its tab. Each chain keeps its plugin loaded, so a parameter changed is measured again at
//! once.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use dyno_analysis::{Metric, Verdict};
use dyno_host::{Event, Parameter};
use dyno_measure::{Against, Measured, Null, Request};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Sizable, TitleBar, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Render, SharedString, Styled, Window, actions,
    div, prelude::*, px,
};

use crate::plot::{PlotView, role_colour};
use crate::session::{self, PluginRef, Session};
use crate::theme;

actions!(
    plugin_dyno,
    [
        OpenPalette,
        MeasureNow,
        SaveReport,
        FitView,
        ShowAll,
        ExportPicture,
        Tool1,
        Tool2,
        Tool3,
        Tool4,
        Tool5,
        Tool6,
        Tool7,
        Tool8,
        Tool9
    ]
);

/// How far a parameter's bar is dragged to go from one end to the other.
const DRAG_SPAN: f32 = 240.0;
/// The most parameters listed at once; some plugins have thousands, and the filter finds the rest.
const LISTED: usize = 200;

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

    /// The measurements the tool runs, one tab each.
    fn tabs(self) -> Vec<Request> {
        match self {
            Tool::Response => vec![Request::Response(Default::default())],
            Tool::Harmonics => vec![Request::Harmonics(Default::default())],
            Tool::Aliasing => vec![Request::Aliasing(Default::default())],
            Tool::Dynamics => vec![
                Request::Step(Default::default()),
                Request::Curve(Default::default()),
                Request::Timing(Default::default()),
            ],
            Tool::Scope => vec![Request::Scope(Default::default())],
            Tool::Decay => vec![Request::Decay(Default::default())],
            Tool::Latency => vec![Request::Latency(Default::default())],
            Tool::Null => [Against::Dry, Against::Itself, Against::Reference]
                .into_iter()
                .map(|against| {
                    Request::Null(Null {
                        against,
                        ..Default::default()
                    })
                })
                .collect(),
            Tool::Speed => vec![Request::Speed(Default::default())],
        }
    }
}

enum SlotState {
    Loading(PluginRef),
    Ready(Box<Session>),
    Failed(PluginRef, String),
}

/// A plugin in a chain, in its own helper.
struct Slot {
    id: u64,
    state: SlotState,
    bypassed: bool,
}

impl Slot {
    fn plugin(&self) -> &PluginRef {
        match &self.state {
            SlotState::Loading(p) | SlotState::Failed(p, _) => p,
            SlotState::Ready(s) => &s.plugin,
        }
    }

    fn session(&self) -> Option<&Session> {
        match &self.state {
            SlotState::Ready(s) => Some(s),
            _ => None,
        }
    }
}

/// Plugins in a row, as in a DAW: A is measured, B is the reference.
#[derive(Default)]
struct Chain {
    slots: Vec<Slot>,
}

impl Chain {
    /// The plugins that are not bypassed, when every one of them is loaded.
    fn active(&self) -> Option<Vec<Session>> {
        let on: Vec<&Slot> = self.slots.iter().filter(|s| !s.bypassed).collect();
        if on.is_empty() {
            return None;
        }
        on.iter().map(|s| s.session().cloned()).collect()
    }

    /// The first plugin not bypassed that is still loading or failed to.
    fn waiting(&self) -> Option<&Slot> {
        self.slots
            .iter()
            .filter(|s| !s.bypassed)
            .find(|s| s.session().is_none())
    }

    fn names(&self) -> Option<String> {
        let names: Vec<&str> = self
            .slots
            .iter()
            .filter(|s| !s.bypassed)
            .map(|s| s.plugin().name.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(" + "))
    }

    /// How `dyno` is told to load the chain, quoted when it is several plugins.
    fn command_name(&self) -> Option<String> {
        let names: Vec<String> = self
            .slots
            .iter()
            .filter(|s| !s.bypassed)
            .map(|s| s.plugin().command_name())
            .collect();
        match names.len() {
            0 => None,
            1 => names.into_iter().next(),
            _ => Some(format!("'{}'", names.join(" + "))),
        }
    }

    /// A `--set` for each parameter moved from its default in the plugins not bypassed, so the command measures
    /// what the window does.
    fn sets(&self) -> String {
        let parameters: Vec<&Parameter> = self
            .slots
            .iter()
            .filter(|s| !s.bypassed)
            .filter_map(Slot::session)
            .flat_map(|s| &s.parameters)
            .collect();
        set_args(&parameters)
    }

    fn ids(&self) -> Option<String> {
        let ids: Vec<&str> = self
            .slots
            .iter()
            .filter(|s| !s.bypassed)
            .map(|s| s.plugin().id.as_str())
            .collect();
        (!ids.is_empty()).then(|| ids.join(" + "))
    }
}

enum State {
    Running,
    Done(Box<Measured>),
    Failed(String),
}

/// A parameter being dragged: which, where the drag started, and its value then and now.
struct Drag {
    index: usize,
    start_x: Pixels,
    start: f32,
    now: f32,
}

pub struct Workbench {
    focus: FocusHandle,
    tool: Tool,
    tab: HashMap<Tool, usize>,
    figure: usize,
    side_tab: usize,
    chains: [Chain; 2],
    /// The next slot's id, and the slot whose parameters are shown.
    next_slot: u64,
    selected: Option<u64>,
    results: HashMap<&'static str, State>,
    /// Measurements asked for again while they ran: run once more when they finish.
    again: HashSet<&'static str>,
    plot: Entity<PlotView>,
    library: Result<Vec<PluginRef>, String>,
    /// The palette when it is open, and the chain it picks a plugin for.
    palette: Option<(Entity<CommandState>, usize)>,
    filter: Entity<InputState>,
    drag: Option<Drag>,
    /// Where the last report was saved, or why it was not.
    saved: Option<String>,
    /// Settings changed from a tab's defaults, by tool and tab.
    overrides: HashMap<(Tool, usize), serde_json::Map<String, serde_json::Value>>,
    /// The setting being edited, and its field.
    editing: Option<(String, Entity<InputState>)>,
    /// The sections of numbers folded away.
    collapsed: HashSet<&'static str>,
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, window, cx| theme::follow_system(window, cx))
            .detach();

        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter parameters"));
        cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        let mut this = Self {
            focus: cx.focus_handle(),
            tool: Tool::Dynamics,
            tab: HashMap::new(),
            figure: 0,
            side_tab: 0,
            chains: [Chain::default(), Chain::default()],
            next_slot: 0,
            selected: None,
            results: HashMap::new(),
            again: HashSet::new(),
            plot: cx.new(|_| PlotView::new()),
            library: Ok(vec![]),
            palette: None,
            filter,
            drag: None,
            saved: None,
            overrides: HashMap::new(),
            editing: None,
            collapsed: HashSet::new(),
        };
        this.focus.focus(window, cx);

        // Start with the two test compressors, when they are built, so there is something to see at once.
        let fixture = |name: &str| {
            let built =
                Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../build/host/fixtures/{name}_artefacts"));
            ["Release", "RelWithDebInfo", "Debug"]
                .iter()
                .map(|c| built.join(c).join("VST3").join(format!("{name}.vst3")))
                .find(|p| p.exists())
                .map(PluginRef::from_path)
        };
        if let Some(a) = fixture("DynoCompFaulty") {
            this.load(0, a, cx);
        }
        if let Some(b) = fixture("DynoComp") {
            this.load(1, b, cx);
        }
        this.selected = this.chains[0].slots.first().map(|s| s.id);

        cx.spawn(async move |this, cx| {
            let library = cx.background_spawn(async move { session::library() }).await;
            this.update(cx, |this, cx| {
                this.library = library;
                cx.notify();
            })
            .ok();
        })
        .detach();

        this
    }

    fn slot_mut(&mut self, id: u64) -> Option<&mut Slot> {
        self.chains
            .iter_mut()
            .flat_map(|c| c.slots.iter_mut())
            .find(|s| s.id == id)
    }

    fn slot(&self, id: u64) -> Option<&Slot> {
        self.chains.iter().flat_map(|c| c.slots.iter()).find(|s| s.id == id)
    }

    /// Adds a plugin to the end of a chain, in a helper of its own, and selects it.
    fn load(&mut self, chain: usize, plugin: PluginRef, cx: &mut Context<Self>) {
        let id = self.next_slot;
        self.next_slot += 1;
        self.chains[chain].slots.push(Slot {
            id,
            state: SlotState::Loading(plugin.clone()),
            bypassed: false,
        });
        self.selected = Some(id);
        self.results.clear();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_spawn({
                    let plugin = plugin.clone();
                    async move { session::open(plugin) }
                })
                .await;
            this.update(cx, |this, cx| {
                let state = match opened {
                    Ok((session, events)) => {
                        this.follow(id, events, cx);
                        SlotState::Ready(Box::new(session))
                    }
                    Err(e) => SlotState::Failed(plugin, e),
                };
                // Gone already if it was removed while it loaded.
                if let Some(slot) = this.slot_mut(id) {
                    slot.state = state;
                    this.results.clear();
                    this.open_current(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Follows what a plugin does by itself, until its helper goes: a parameter moved in its own window, or its
    /// latency, is taken in and measured again.
    fn follow(&mut self, id: u64, events: Receiver<Event>, cx: &mut Context<Self>) {
        let events = Arc::new(Mutex::new(events));
        cx.spawn(async move |this, cx| {
            loop {
                let next = Arc::clone(&events);
                let received = cx
                    .background_spawn(async move { next.lock().map_err(|_| ())?.recv().map_err(|_| ()) })
                    .await;
                let Ok(event) = received else { return };
                let still = this.update(cx, |this, cx| {
                    let Some(SlotState::Ready(session)) = this.slot_mut(id).map(|s| &mut s.state) else {
                        return false;
                    };
                    match event {
                        Event::Parameter { index, value, text } => {
                            if let Some(p) = session.parameters.get_mut(index) {
                                p.value = value;
                                p.text = text;
                            }
                        }
                        Event::Latency(samples) => session.latency = samples,
                    }
                    this.remeasure(cx);
                    true
                });
                if !matches!(still, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn open_window(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(session) = self.slot(id).and_then(Slot::session).cloned() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let opened = cx.background_spawn(async move { session::open_window(&session) }).await;
            this.update(cx, |this, cx| {
                if let Err(e) = opened {
                    this.saved = Some(e);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        for chain in &mut self.chains {
            chain.slots.retain(|s| s.id != id);
        }
        if self.selected == Some(id) {
            self.selected = self.chains[0].slots.first().map(|s| s.id);
        }
        self.results.clear();
        self.open_current(cx);
    }

    fn toggle_bypass(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(slot) = self.slot_mut(id) {
            slot.bypassed = !slot.bypassed;
            self.remeasure(cx);
        }
    }

    fn current_tab(&self) -> usize {
        self.tab
            .get(&self.tool)
            .copied()
            .unwrap_or(0)
            .min(self.tool.tabs().len() - 1)
    }

    /// The current tab's measurement, with any settings changed from its defaults.
    fn current_request(&self) -> Request {
        let i = self.current_tab();
        let request = self.tool.tabs().swap_remove(i);
        match self.overrides.get(&(self.tool, i)) {
            Some(changes) => with_changes(&request, changes).unwrap_or(request),
            None => request,
        }
    }

    fn edit_setting(&mut self, key: String, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| InputState::new(window, cx).default_value(text));
        cx.subscribe(&field, |this, field, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => {
                let text = field.read(cx).value().to_string();
                this.apply_setting(&text, cx);
            }
            InputEvent::Blur => {
                this.editing = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        field.focus_handle(cx).focus(window, cx);
        self.editing = Some((key, field));
        cx.notify();
    }

    /// Takes a setting typed in: a number, a word, or numbers with commas for a list. A value the measurement does not
    /// take is refused with its reason, and nothing changes.
    fn apply_setting(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some((key, _)) = self.editing.take() else { return };
        let value = typed(text);
        let slot = (self.tool, self.current_tab());
        let mut changes = self.overrides.get(&slot).cloned().unwrap_or_default();
        changes.insert(key.clone(), value);
        let before = self.current_request();
        match with_changes(&self.tool.tabs().swap_remove(slot.1), &changes) {
            Some(_) => {
                self.overrides.insert(slot, changes);
                self.results.remove(before.title());
                self.saved = None;
                self.remeasure(cx);
            }
            None => self.saved = Some(format!("{key} does not take {text}")),
        }
        cx.notify();
    }

    /// Shows what the current tab measured, measuring it first if it has not been.
    fn open_current(&mut self, cx: &mut Context<Self>) {
        self.figure = 0;
        let request = self.current_request();
        match self.results.get(request.title()) {
            Some(State::Done(measured)) => {
                if let Some(figure) = measured.figures.first().cloned() {
                    self.plot.update(cx, |plot, cx| plot.set(figure, cx));
                }
            }
            Some(State::Running) => {}
            _ => self.measure(request, cx),
        }
        cx.notify();
    }

    fn measure(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some(a) = self.chains[0].active() else {
            return;
        };
        let b = self.chains[1].active();
        let kind = request.title();
        if matches!(self.results.get(kind), Some(State::Running)) {
            self.again.insert(kind);
            return;
        }
        self.results.insert(kind, State::Running);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { session::run(&a, b.as_deref(), &request) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(measured) => {
                        let shown = this.current_request().title() == kind;
                        let figure = measured.figures.get(this.figure).or(measured.figures.first()).cloned();
                        if shown && let Some(figure) = figure {
                            this.plot.update(cx, |plot, cx| plot.set(figure, cx));
                        }
                        this.results.insert(kind, State::Done(Box::new(measured)));
                    }
                    Err(e) => {
                        this.results.insert(kind, State::Failed(e));
                    }
                }
                if this.again.remove(kind) && this.current_request().title() == kind {
                    this.results.remove(kind);
                    this.measure(this.current_request(), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Everything measured so far is stale; the current tab is measured again.
    fn remeasure(&mut self, cx: &mut Context<Self>) {
        let running: Vec<_> = self
            .results
            .iter()
            .filter(|(_, s)| matches!(s, State::Running))
            .map(|(k, _)| *k)
            .collect();
        self.results.retain(|_, s| matches!(s, State::Running));
        self.again.extend(running);
        self.measure(self.current_request(), cx);
        cx.notify();
    }

    fn set_parameter(&mut self, index: usize, value: f32, cx: &mut Context<Self>) {
        let Some(id) = self.selected else { return };
        let Some(session) = self.slot(id).and_then(Slot::session).cloned() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let set = cx
                .background_spawn(async move { session::set(&session, index, value) })
                .await;
            this.update(cx, |this, cx| {
                if let (Ok((value, text)), Some(SlotState::Ready(session))) =
                    (set, this.slot_mut(id).map(|s| &mut s.state))
                    && let Some(p) = session.parameters.get_mut(index)
                {
                    p.value = value;
                    p.text = text;
                }
                this.remeasure(cx);
            })
            .ok();
        })
        .detach();
    }

    fn measured(&self) -> Option<&Measured> {
        match self.results.get(self.current_request().title())? {
            State::Done(m) => Some(m),
            _ => None,
        }
    }

    fn failing(&self, tool: Tool) -> bool {
        tool.tabs()
            .iter()
            .any(|r| matches!(self.results.get(r.title()), Some(State::Done(m)) if m.failures() > 0))
    }

    fn command(&self) -> String {
        let request = self.current_request();
        let kind = request.kind();
        // Settings that differ from the kind's own defaults go with the command, so it measures what is shown.
        let with = match (
            serde_json::to_value(&request),
            serde_json::from_value::<Request>(serde_json::json!({ "kind": kind })),
        ) {
            (Ok(serde_json::Value::Object(mut fields)), Ok(default)) if default != request => {
                fields.remove("kind");
                format!(" --with '{}'", serde_json::Value::Object(fields))
            }
            _ => String::new(),
        };
        let sets = self.chains[0].sets();
        match (self.chains[0].command_name(), self.chains[1].command_name()) {
            (Some(a), Some(b)) => format!("dyno measure {kind} {a} --ref {b}{with}{sets} --json"),
            (Some(a), None) => format!("dyno measure {kind} {a}{with}{sets} --json"),
            _ => "dyno plugins".into(),
        }
    }

    /// Shows the figure `id` zoomed to `at`, where a finding was found.
    fn show_place(&mut self, id: &str, at: f64, cx: &mut Context<Self>) {
        let Some((i, figure)) = self.measured().and_then(|m| {
            m.figures
                .iter()
                .enumerate()
                .find(|(_, f)| f.id == id)
                .map(|(i, f)| (i, f.clone()))
        }) else {
            return;
        };
        self.figure = i;
        self.plot.update(cx, |plot, cx| {
            plot.set(figure, cx);
            plot.focus(at, cx);
        });
        cx.notify();
    }

    fn choose_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(&tool) = Tool::ALL.get(index) {
            self.tool = tool;
            self.open_current(cx);
        }
    }

    /// Writes the picture shown, as it is drawn for reports, to SVG and PNG, and shows it in the Finder.
    fn export_picture(&mut self, cx: &mut Context<Self>) {
        let Some(figure) = self.measured().and_then(|m| m.figures.get(self.figure).cloned()) else {
            return;
        };
        let name = self.chains[0].names().unwrap_or_default().replace(' ', "-");
        cx.spawn(async move |this, cx| {
            let written = cx
                .background_spawn(async move {
                    let seconds = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    let dir = std::env::current_dir()?.join("reports").join("pictures");
                    std::fs::create_dir_all(&dir)?;
                    let stem = dir.join(format!("{name}-{}-{seconds}", figure.id));
                    let svg = dyno_plot::to_svg(&figure);
                    std::fs::write(stem.with_extension("svg"), &svg)?;
                    if let Some(png) = dyno_report::png(&svg) {
                        std::fs::write(stem.with_extension("png"), png)?;
                    }
                    let _ = std::process::Command::new("open")
                        .arg("-R")
                        .arg(stem.with_extension("svg"))
                        .status();
                    std::io::Result::Ok(stem.with_extension("svg"))
                })
                .await;
            this.update(cx, |this, cx| {
                this.saved = Some(match written {
                    Ok(path) => format!("Exported {}", path.display()),
                    Err(e) => format!("Could not export: {e}"),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Writes everything measured so far as a report folder, as `dyno run` would, and shows it in the Finder.
    fn save_report(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.chains[0].ids() else {
            return;
        };
        let b = self.chains[1].ids();
        let name = self.chains[0].names().unwrap_or_default();
        let mut done: Vec<(String, Measured)> = Tool::ALL
            .iter()
            .flat_map(|t| t.tabs())
            .filter_map(|r| match self.results.get(r.title()) {
                Some(State::Done(m)) => Some((r.title().to_owned(), (**m).clone())),
                _ => None,
            })
            .collect();
        if done.is_empty() {
            self.saved = Some("Nothing measured to save".into());
            cx.notify();
            return;
        }
        done.dedup_by(|x, y| x.0 == y.0);
        cx.spawn(async move |this, cx| {
            let written = cx
                .background_spawn(async move {
                    let seconds = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    let dir = std::env::current_dir()?
                        .join("reports")
                        .join(format!("{}-{seconds}", name.replace(' ', "-")));
                    let mut report = dyno_report::Report::new(&a, b.as_deref(), done);
                    report.write(&dir)?;
                    let _ = std::process::Command::new("open")
                        .arg("-R")
                        .arg(dir.join("summary.md"))
                        .status();
                    std::io::Result::Ok(dir)
                })
                .await;
            this.update(cx, |this, cx| {
                this.saved = Some(match written {
                    Ok(dir) => format!("Saved to {}", dir.display()),
                    Err(e) => format!("Could not save: {e}"),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_palette(&mut self, chain: usize, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.focus_handle(cx).focus(window, cx);
        self.palette = Some((state, chain));
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn palette(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (state, chain) = self.palette.as_ref()?;
        let chain = *chain;
        let plugins = self.library.as_ref().cloned().unwrap_or_default();
        let this = cx.entity().downgrade();
        let confirm_this = this.clone();
        let confirm_plugins = plugins.clone();

        let tools = CommandGroup::new().label("Tools").items(
            Tool::ALL
                .iter()
                .map(|t| CommandItem::new().label(t.name()).icon(Icon::new(t.icon()))),
        );
        let library = CommandGroup::new()
            .label(if chain == 0 {
                "Add to A, the plugins measured"
            } else {
                "Add to B, the reference"
            })
            .items(plugins.iter().map(|p| {
                CommandItem::new()
                    .label(format!("{}  ·  {}", p.name, p.format.to_uppercase()))
                    .keywords([p.format.clone()])
                    .icon(Icon::new(Lucide::Layers))
            }));

        let palette = Command::new(state)
            .group(tools)
            .group(library)
            .placeholder("Search plugins and tools")
            .max_h(px(420.0))
            .on_confirm(move |path, window, cx| {
                let _ = confirm_this.update(cx, |this, cx| {
                    if path.section == 0 {
                        if let Some(&tool) = Tool::ALL.get(path.row) {
                            this.tool = tool;
                            this.open_current(cx);
                        }
                    } else if let Some(plugin) = confirm_plugins.get(path.row) {
                        this.load(chain, plugin.clone(), cx);
                    }
                    this.close_palette(window, cx);
                });
            })
            .on_cancel(move |window, cx| {
                let _ = this.update(cx, |this, cx| this.close_palette(window, cx));
            });

        Some(
            div()
                .id("scrim")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(72.0))
                .bg(with_alpha(gpui_kit::black(), 0.35))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                )
                .child(
                    div()
                        .id("palette")
                        .w(px(560.0))
                        .h_auto()
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().popover)
                        .shadow_lg()
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(palette),
                ),
        )
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let search = Button::new("search")
            .outline()
            .small()
            .w(px(420.0))
            .icon(Icon::new(IconName::Search))
            .label("Search plugins and tools          ⌘K")
            .accessibility_label("Search plugins and tools")
            .on_click(cx.listener(|this, _, window, cx| this.open_palette(0, window, cx)));

        TitleBar::new().child(
            h_flex()
                .w_full()
                .pr_2()
                .justify_between()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Plugin Dyno"))
                .child(search)
                .child(
                    Button::new("save")
                        .ghost()
                        .small()
                        .icon(Icon::new(Lucide::FileText))
                        .label("Save report")
                        .on_click(cx.listener(|this, _, _, cx| this.save_report(cx))),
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
            let (tag, role) = if index == 0 {
                ("A", "Under test")
            } else {
                ("B", "Reference")
            };
            let entity = cx.entity().downgrade();
            let item = SidebarMenuItem::new(format!("{tag}  {role}"))
                .icon(Icon::new(Lucide::Layers).text_color(colour))
                .default_open(true)
                .click_to_open(true)
                .suffix(move |_, _| {
                    let entity = entity.clone();
                    Button::new(SharedString::from(format!("add-{index}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip("Choose a plugin")
                        .accessibility_label(if index == 0 {
                            "Add a plugin to A"
                        } else {
                            "Add a plugin to B"
                        })
                        .on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |this, cx| this.open_palette(index, window, cx));
                        })
                });

            let selected = self.selected;
            item.children(chain.slots.iter().map(|slot| {
                let id = slot.id;
                let (detail, warn) = match &slot.state {
                    _ if slot.bypassed => ("Off".to_string(), false),
                    SlotState::Loading(_) => ("Loading…".to_string(), false),
                    SlotState::Ready(s) => (s.plugin.format.to_uppercase(), false),
                    SlotState::Failed(..) => ("Failed".to_string(), true),
                };
                let bypassed = slot.bypassed;
                let (bypass_entity, remove_entity) = (cx.entity().downgrade(), cx.entity().downgrade());
                SidebarMenuItem::new(slot.plugin().name.clone())
                    .active(selected == Some(id))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(id);
                        this.side_tab = 1;
                        cx.notify();
                    }))
                    .suffix(move |_, cx| {
                        let (bypass_entity, remove_entity) = (bypass_entity.clone(), remove_entity.clone());
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .px_1()
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .text_xs()
                                    .text_color(if warn {
                                        cx.theme().warning
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .child(detail.clone()),
                            )
                            .child(
                                Button::new(SharedString::from(format!("bypass-{id}")))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(Lucide::Power))
                                    .tooltip(if bypassed { "Turn on" } else { "Bypass" })
                                    .accessibility_label(if bypassed { "Turn on" } else { "Bypass" })
                                    .on_click(move |_, _, cx| {
                                        let _ = bypass_entity.update(cx, |this, cx| this.toggle_bypass(id, cx));
                                    }),
                            )
                            .child(
                                Button::new(SharedString::from(format!("remove-{id}")))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .tooltip("Remove")
                                    .accessibility_label("Remove")
                                    .on_click(move |_, _, cx| {
                                        let _ = remove_entity.update(cx, |this, cx| this.remove(id, cx));
                                    }),
                            )
                    })
            }))
        }));

        let library = match &self.library {
            Ok(list) if list.is_empty() => "Reading installed plugins…".to_string(),
            Ok(list) => format!("{} plugins installed", list.len()),
            Err(e) => e.clone(),
        };

        Sidebar::new("sidebar")
            .w(px(232.0))
            .child(SidebarGroup::new("Tools").child(tools))
            .child(SidebarGroup::new("Chains").child(chains))
            .footer(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(library),
                    )
                    .child(
                        Button::new("add")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label("Choose a plugin")
                            .on_click(cx.listener(|this, _, window, cx| this.open_palette(0, window, cx))),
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
            .children(tabs.iter().enumerate().map(|(i, r)| {
                Tab::new().label(r.title()).on_click(cx.listener(move |this, _, _, cx| {
                    this.tab.insert(tool, i);
                    this.open_current(cx);
                }))
            }));

        let a = &self.chains[0];
        let body: AnyElement = match (a.slots.is_empty(), a.waiting(), a.active()) {
            (true, _, _) => empty(
                Icon::new(IconName::Plus),
                "Choose a plugin to measure".into(),
                "Search the installed plugins with ⌘K, or the + beside chain A.".into(),
                cx,
            ),
            (
                _,
                Some(Slot {
                    state: SlotState::Loading(p),
                    ..
                }),
                _,
            ) => empty(
                Icon::new(Lucide::Layers),
                format!("Loading {}…", p.name),
                p.id.clone(),
                cx,
            ),
            (
                _,
                Some(Slot {
                    state: SlotState::Failed(p, e),
                    ..
                }),
                _,
            ) => empty(
                Icon::new(Lucide::CircleAlert),
                format!("Could not load {}", p.name),
                e.clone(),
                cx,
            ),
            (_, _, None) => empty(
                Icon::new(Lucide::Power),
                "Every plugin in A is bypassed".into(),
                "Turn one on to measure.".into(),
                cx,
            ),
            _ => match self.results.get(tabs[selected].title()) {
                Some(State::Done(_)) => div().size_full().child(self.plot.clone()).into_any_element(),
                Some(State::Failed(e)) => empty(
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
        let figures: Vec<String> = self
            .measured()
            .map(|m| m.figures.iter().map(|f| f.title.clone()).collect())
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
                            if let Some(figure) = this.measured().and_then(|m| m.figures.get(i).cloned()) {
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
            .child(
                div()
                    .id("figure-switch")
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .children(switch),
            )
            .when(self.measured().is_some(), |row| {
                row.child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .child(
                            Button::new("fit")
                                .ghost()
                                .xsmall()
                                .label("Fit")
                                .tooltip("Fit the height to what is shown (⌘F); Option and scroll zooms it")
                                .on_click(cx.listener(|this, _, _, cx| this.plot.update(cx, |p, cx| p.fit_y(cx)))),
                        )
                        .child(
                            Button::new("show-all")
                                .ghost()
                                .xsmall()
                                .label("Show all")
                                .tooltip("Everything, on both axes (⌘0, or double-click)")
                                .on_click(cx.listener(|this, _, _, cx| this.plot.update(cx, |p, cx| p.reset(cx)))),
                        )
                        .child(
                            Button::new("export")
                                .ghost()
                                .xsmall()
                                .label("Export")
                                .tooltip("This picture as SVG and PNG (⌘E)")
                                .on_click(cx.listener(|this, _, _, cx| this.export_picture(cx))),
                        ),
                )
            })
            .children(self.chains.iter().enumerate().filter_map(|(index, chain)| {
                let names = chain.names()?;
                Some(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(div().w(px(14.0)).h(px(2.0)).bg(chain_colour(index, cx)))
                        .child(format!("{}  {names}", if index == 0 { "A" } else { "B" })),
                )
            }))
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(div().size(px(7.0)).rounded_full().bg(cx.theme().warning))
                    .child("outside its limit"),
            )
    }

    fn signal_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let request = self.current_request();
        let running = matches!(self.results.get(request.title()), Some(State::Running));
        let chips = settings_chips(&request);
        let editing = self.editing.as_ref().map(|(key, field)| {
            h_flex()
                .gap_2()
                .px_2()
                .text_xs()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(key.replace('_', " ")),
                )
                .child(div().w(px(180.0)).child(Input::new(field).small()))
                .child(div().text_color(cx.theme().muted_foreground).child("Enter to apply"))
        });
        let ready = self.chains[0].active().is_some();

        div().px_3().pb_3().child(
            h_flex()
                .gap_1()
                .p_1()
                .rounded(px(10.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().sidebar)
                .children(editing)
                .when(self.editing.is_none(), |bar| {
                    bar.children(chips.into_iter().enumerate().map(|(i, (key, label, text))| {
                        Button::new(SharedString::from(format!("chip-{i}")))
                            .ghost()
                            .small()
                            .label(label)
                            .tooltip("Change it")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_setting(key.clone(), text.clone(), window, cx)
                            }))
                    }))
                })
                .child(div().flex_1())
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .px_2()
                        .child(format!(
                            "{} kHz · {} samples · offline",
                            session::RATE / 1000.0,
                            session::BLOCK
                        )),
                )
                .child(
                    Button::new("measure")
                        .primary()
                        .small()
                        .icon(Icon::new(Lucide::Play))
                        .label("Measure")
                        .loading(running)
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, _, cx| this.remeasure(cx))),
                ),
        )
    }

    fn side_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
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

        let body: AnyElement = match self.side_tab {
            0 => match self.measured() {
                Some(m) => metric_list(m, &self.collapsed, cx).into_any_element(),
                None => quiet_note("Nothing measured yet.", cx),
            },
            _ => self.parameter_list(cx),
        };

        v_flex()
            .w(px(312.0))
            .h_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .child(h_flex().px_3().border_b_1().border_color(cx.theme().border).child(tabs))
            .child(div().id("side").flex_1().overflow_y_scroll().child(body))
    }

    fn parameter_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(id) = self.selected else {
            return quiet_note("Choose a plugin to see its parameters.", cx);
        };
        let Some(session) = self.slot(id).and_then(Slot::session) else {
            return quiet_note("Its parameters show once it has loaded.", cx);
        };
        let query = self.filter.read(cx).value().to_lowercase();
        let matching: Vec<(usize, &dyno_host::Parameter)> = session
            .parameters
            .iter()
            .enumerate()
            .filter(|(_, p)| p.automatable && (query.is_empty() || p.name.to_lowercase().contains(&query)))
            .collect();
        let total = matching.len();
        let (accent, track, quiet) = (cx.theme().info, cx.theme().border, cx.theme().muted_foreground);

        v_flex()
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(session.plugin.name.clone()),
                            )
                            .child(
                                div()
                                    .text_color(quiet)
                                    .child(format!("{} parameters", session.parameters.len())),
                            ),
                    )
                    .child(
                        Button::new("open-window")
                            .small()
                            .icon(Icon::new(Lucide::PanelRight))
                            .label("Open its window")
                            .on_click(cx.listener(move |this, _, _, cx| this.open_window(id, cx))),
                    )
                    .child(Input::new(&self.filter).small().cleanable(true)),
            )
            .children(matching.into_iter().take(LISTED).map(|(index, p)| {
                let dragging = self.drag.as_ref().filter(|d| d.index == index);
                let value = dragging.map_or(p.value, |d| d.now);
                let text = if dragging.is_some() {
                    format!("{:.0} %", value * 100.0)
                } else {
                    p.text.clone()
                };
                v_flex()
                    .id(SharedString::from(format!("param-{index}")))
                    .px_3()
                    .py(px(5.0))
                    .gap_1()
                    .cursor_ew_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            this.drag = Some(Drag {
                                index,
                                start_x: e.position.x,
                                start: value,
                                now: value,
                            });
                            cx.notify();
                        }),
                    )
                    .child(
                        h_flex()
                            .text_xs()
                            .child(div().flex_1().min_w_0().truncate().child(p.name.clone()))
                            .child(div().text_color(quiet).child(text)),
                    )
                    .child(
                        div()
                            .h(px(3.0))
                            .w_full()
                            .rounded_full()
                            .bg(track)
                            .child(div().h_full().rounded_full().bg(accent).w(gpui_kit::relative(value))),
                    )
            }))
            .when(total > LISTED, |list| {
                list.child(quiet_note(
                    &format!("{} more: filter to find them.", total - LISTED),
                    cx,
                ))
            })
            .into_any_element()
    }

    fn on_drag_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.drag
            && event.dragging()
        {
            let dx = f32::from(event.position.x - drag.start_x);
            drag.now = (drag.start + dx / DRAG_SPAN).clamp(0.0, 1.0);
            cx.notify();
        }
    }

    fn on_drag_end(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            if (drag.now - drag.start).abs() > f32::EPSILON {
                self.set_parameter(drag.index, drag.now, cx);
            }
            cx.notify();
        }
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = match self.results.get(self.current_request().title()) {
            None => "Nothing measured".to_string(),
            Some(State::Running) => "Measuring".to_string(),
            Some(State::Done(m)) => match m.failures() {
                0 => "A passes".to_string(),
                1 => "A: 1 fault".to_string(),
                n => format!("A: {n} faults"),
            },
            Some(State::Failed(_)) => "Could not measure".to_string(),
        };
        let latency = self.chains[0].active().map(|a| {
            format!(
                "A reports {} samples of latency",
                a.iter().map(|s| s.latency).sum::<i64>()
            )
        });
        let command = self.command();
        StatusBar::new()
            .left(
                h_flex()
                    .flex_none()
                    .gap_3()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Plugin Dyno {}", env!("CARGO_PKG_VERSION")))
                    .child(state)
                    .children(latency)
                    .children(self.saved.clone()),
            )
            .right(
                h_flex()
                    .min_w_0()
                    .max_w(px(640.0))
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(command.clone()),
                    )
                    .child(
                        Button::new("copy")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(Lucide::Copy))
                            .tooltip("Copy as command")
                            .accessibility_label("Copy as command")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()))
                            }),
                    ),
            )
    }
}

impl Focusable for Workbench {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workbench {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("workbench")
            .track_focus(&self.focus)
            .key_context("Workbench")
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| this.open_palette(0, window, cx)))
            .on_action(cx.listener(|this, _: &MeasureNow, _, cx| this.remeasure(cx)))
            .on_action(cx.listener(|this, _: &SaveReport, _, cx| this.save_report(cx)))
            .on_action(cx.listener(|this, _: &FitView, _, cx| this.plot.update(cx, |p, cx| p.fit_y(cx))))
            .on_action(cx.listener(|this, _: &ShowAll, _, cx| this.plot.update(cx, |p, cx| p.reset(cx))))
            .on_action(cx.listener(|this, _: &ExportPicture, _, cx| this.export_picture(cx)))
            .on_action(cx.listener(|this, _: &Tool1, _, cx| this.choose_tool(0, cx)))
            .on_action(cx.listener(|this, _: &Tool2, _, cx| this.choose_tool(1, cx)))
            .on_action(cx.listener(|this, _: &Tool3, _, cx| this.choose_tool(2, cx)))
            .on_action(cx.listener(|this, _: &Tool4, _, cx| this.choose_tool(3, cx)))
            .on_action(cx.listener(|this, _: &Tool5, _, cx| this.choose_tool(4, cx)))
            .on_action(cx.listener(|this, _: &Tool6, _, cx| this.choose_tool(5, cx)))
            .on_action(cx.listener(|this, _: &Tool7, _, cx| this.choose_tool(6, cx)))
            .on_action(cx.listener(|this, _: &Tool8, _, cx| this.choose_tool(7, cx)))
            .on_action(cx.listener(|this, _: &Tool9, _, cx| this.choose_tool(8, cx)))
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_mouse_move(cx.listener(Self::on_drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.on_drag_end(cx)))
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(cx))
                    .child(self.centre(cx))
                    .child(self.side_panel(cx)),
            )
            .child(self.status_bar(cx))
            .children(self.palette(cx))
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

/// A request's settings as chips: each one's key, its label ("frequency 1000") and its value as text to edit.
fn settings_chips(request: &Request) -> Vec<(String, String, String)> {
    let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(request) else {
        return vec![];
    };
    fields
        .into_iter()
        .filter(|(k, _)| k != "kind")
        .map(|(k, v)| {
            let (shown, text) = match &v {
                serde_json::Value::Number(n) => {
                    let f = n.as_f64().map_or(n.to_string(), |f| format!("{f}"));
                    (f.clone(), f)
                }
                serde_json::Value::Array(items) => (
                    format!("{} values", items.len()),
                    items.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "),
                ),
                other => {
                    let t = other.to_string().trim_matches('"').to_owned();
                    (t.clone(), t)
                }
            };
            let label = format!("{} {shown}", k.replace('_', " "));
            (k, label, text)
        })
        .collect()
}

/// A setting as typed: numbers with commas are a list, a number is a number, true and false are themselves, and
/// anything else is a word.
fn typed(text: &str) -> serde_json::Value {
    let text = text.trim();
    let number = |t: &str| t.trim().parse::<f64>().ok().map(serde_json::Value::from);
    if text.contains(',')
        && let Some(list) = text.split(',').map(number).collect::<Option<Vec<_>>>()
    {
        return serde_json::Value::Array(list);
    }
    match (number(text), text) {
        (Some(n), _) => n,
        (None, "true") => serde_json::Value::Bool(true),
        (None, "false") => serde_json::Value::Bool(false),
        _ => serde_json::Value::String(text.to_owned()),
    }
}

/// `request` with `changes` laid over its settings, if the measurement takes them.
fn with_changes(request: &Request, changes: &serde_json::Map<String, serde_json::Value>) -> Option<Request> {
    let mut fields = match serde_json::to_value(request).ok()? {
        serde_json::Value::Object(fields) => fields,
        _ => return None,
    };
    for (k, v) in changes {
        // A list typed with a single value is still a list.
        let v = match (fields.get(k), v) {
            (Some(serde_json::Value::Array(_)), serde_json::Value::Number(_)) => {
                serde_json::Value::Array(vec![v.clone()])
            }
            _ => v.clone(),
        };
        fields.insert(k.clone(), v);
    }
    serde_json::from_value(serde_json::Value::Object(fields)).ok()
}

/// `--set 'Name=text'` for each parameter not at its default, quoted for a shell.
fn set_args(parameters: &[&Parameter]) -> String {
    parameters
        .iter()
        .filter(|p| (p.value - p.default).abs() > 1e-6)
        .map(|p| format!(" --set '{}'", format!("{}={}", p.name, p.text).replace('\'', "'\\''")))
        .collect()
}

fn quiet_note(text: &str, cx: &mut Context<Workbench>) -> AnyElement {
    div()
        .p_3()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.to_owned())
        .into_any_element()
}

fn empty(icon: Icon, title: String, detail: String, cx: &mut Context<Workbench>) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .px_6()
        .child(icon.large().text_color(cx.theme().muted_foreground))
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
        .child(
            div()
                .max_w(px(520.0))
                .text_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(detail),
        )
        .into_any_element()
}

fn metric_list(o: &Measured, collapsed: &HashSet<&'static str>, cx: &mut Context<Workbench>) -> impl IntoElement {
    let faults = o.failures();
    let warning = cx.theme().warning;
    let judged = o.metrics.iter().any(|m| m.verdict != Verdict::Info);
    let (title, tone) = match (faults, judged) {
        (0, false) => ("Nothing here has a limit".to_string(), None),
        (0, true) => ("A passes all of its limits".to_string(), None),
        (1, _) => ("A fails 1 of its limits".to_string(), Some(warning)),
        (n, _) => (format!("A fails {n} of its limits"), Some(warning)),
    };
    let (border, ink, quiet) = (cx.theme().border, cx.theme().foreground, cx.theme().muted_foreground);
    let summary = v_flex()
        .m_3()
        .p_3()
        .gap_2()
        .rounded(px(8.0))
        .border_1()
        .border_color(tone.map_or(border, |t| with_alpha(t, 0.4)))
        .when_some(tone, |d, t| d.bg(with_alpha(t, 0.08)))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tone.unwrap_or(ink))
                .child(title),
        )
        .children(o.findings.iter().enumerate().map(|(i, finding)| {
            let place = finding.at.zip(finding.figure.clone());
            let dot = match finding.verdict {
                Verdict::Fail | Verdict::Near => warning,
                Verdict::Pass | Verdict::Info => quiet,
            };
            h_flex()
                .id(SharedString::from(format!("finding-{i}")))
                .items_start()
                .gap_2()
                .text_xs()
                .text_color(ink)
                .child(div().mt(px(5.0)).size(px(5.0)).flex_none().rounded_full().bg(dot))
                .child(div().flex_1().min_w_0().child(finding.text.clone()))
                .when_some(place, |row, (at, figure)| {
                    row.cursor_pointer()
                        .rounded(px(4.0))
                        .hover(|s| s.opacity(0.8))
                        .on_click(cx.listener(move |this, _, _, cx| this.show_place(&figure, at, cx)))
                })
        }))
        .when_some(o.reference.clone(), |d, b| {
            d.child(
                div()
                    .text_xs()
                    .text_color(quiet)
                    .child(format!("Beside {b}, the reference.")),
            )
        });

    let mut sections: Vec<(&'static str, Vec<&Metric>)> = vec![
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
                let shut = collapsed.contains(title);
                v_flex()
                    .child(
                        h_flex().px_2().pt_2().child(
                            Button::new(SharedString::from(format!("section-{title}")))
                                .ghost()
                                .xsmall()
                                .icon(if shut {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                })
                                .label(format!("{}  {}", title.to_uppercase(), ms.len()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.collapsed.remove(title) {
                                        this.collapsed.insert(title);
                                    }
                                    cx.notify();
                                })),
                        ),
                    )
                    .children(ms.into_iter().filter(|_| !shut).enumerate().map(|(row, m)| {
                        let (hover, quiet, ink) =
                            (cx.theme().accent, cx.theme().muted_foreground, cx.theme().foreground);
                        let fail = m.verdict == Verdict::Fail;
                        let limit = m.limit.as_ref().map(limit_text).unwrap_or_default();
                        let about = match m.limit.as_ref().and_then(|l| l.why.clone()) {
                            Some(why) => format!("{}. Limit: {why}.", m.about),
                            None => m.about.clone(),
                        };
                        let at = m.at;
                        h_flex()
                            .id(SharedString::from(format!("metric-{title}-{row}")))
                            .px_3()
                            .py(px(3.0))
                            .gap_2()
                            .text_xs()
                            .hover(move |s| s.bg(hover))
                            .tooltip(move |window, cx| Tooltip::new(about.clone()).build(window, cx))
                            .when_some(at, |row, at| {
                                row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                    this.plot.update(cx, |plot, cx| plot.focus(at, cx));
                                }))
                            })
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
                            .child(
                                div()
                                    .w(px(56.0))
                                    .flex_none()
                                    .text_right()
                                    .text_color(quiet)
                                    .child(limit),
                            )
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

fn value(v: f64, unit: &str) -> String {
    let digits = if unit.is_empty() || v.abs() >= 100.0 { 0 } else { 1 };
    if unit.is_empty() {
        format!("{v:.digits$}")
    } else {
        format!("{v:.digits$} {unit}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_typed_as_they_read() {
        assert_eq!(typed("500"), serde_json::json!(500.0));
        assert_eq!(typed("-40, -20"), serde_json::json!([-40.0, -20.0]));
        assert_eq!(typed("left"), serde_json::json!("left"));
        assert_eq!(typed("true"), serde_json::json!(true));
    }

    #[test]
    fn parameters_moved_from_their_defaults_go_with_the_command() {
        let parameter = |name: &str, value: f32, text: &str| Parameter {
            index: 0,
            id: None,
            name: name.into(),
            label: String::new(),
            value,
            text: text.into(),
            default: 0.5,
            default_text: "0.0".into(),
            steps: 0,
            discrete: false,
            boolean: false,
            automatable: true,
            bypass: false,
            values: None,
        };
        let (gain, mode, untouched) = (
            parameter("Gain", 0.25, "-12.0"),
            parameter("Bob's Mode", 1.0, "Fast"),
            parameter("Mix", 0.5, "50"),
        );
        assert_eq!(
            set_args(&[&gain, &mode, &untouched]),
            " --set 'Gain=-12.0' --set 'Bob'\\''s Mode=Fast'"
        );
    }

    #[test]
    fn changes_are_taken_only_when_the_measurement_takes_them() {
        let step = Request::Step(Default::default());
        let mut changes = serde_json::Map::new();
        changes.insert("frequency".into(), serde_json::json!(500.0));
        let changed = with_changes(&step, &changes).expect("a frequency is a number");
        assert_eq!(serde_json::to_value(&changed).unwrap()["frequency"], 500.0);

        changes.insert("frequency".into(), serde_json::json!("loud"));
        assert!(with_changes(&step, &changes).is_none());

        let response = Request::Response(Default::default());
        let mut levels = serde_json::Map::new();
        levels.insert("levels".into(), serde_json::json!(-6.0));
        let one = with_changes(&response, &levels).expect("one level is still a list");
        assert_eq!(serde_json::to_value(&one).unwrap()["levels"], serde_json::json!([-6.0]));
    }
}
