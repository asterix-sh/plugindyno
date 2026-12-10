//! A plugin kept loaded for a chain, so a parameter can be changed and measured again at once, without loading it
//! again. Its helper is driven from background tasks; the lock keeps one of them at it at a time.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use dyno_analysis::Limits;
use dyno_hardware::{Hardware, Interface};
use dyno_host::{Audio, Event, Listed, Parameter, Plugin, Processor, Series, find_helper};
use dyno_measure::{Against, Measured, Request, compare, measure, null_pair, short_name};

pub const RATE: f64 = 48000.0;
pub const BLOCK: usize = 512;

/// A plugin as `dyno` names it to load it: `vst3:/path/To.vst3` or `au:aufx,Subt,Manu`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginRef {
    pub format: String,
    pub name: String,
    pub id: String,
}

impl PluginRef {
    pub fn from_listed(listed: &Listed) -> Self {
        let id = match listed.format.as_str() {
            "au" => format!("au:{}", listed.id.rsplit('/').next().unwrap_or(&listed.id)),
            other => format!("{other}:{}", listed.id),
        };
        Self {
            format: listed.format.clone(),
            name: listed.name.clone(),
            id,
        }
    }

    pub fn from_path(path: PathBuf) -> Self {
        let path = path.canonicalize().unwrap_or(path);
        let id = format!("vst3:{}", path.display());
        Self {
            format: "vst3".into(),
            name: short_name(&id),
            id,
        }
    }

    /// How `dyno` is told to load it in a command a person reads.
    pub fn command_name(&self) -> String {
        if self.format == "vst3" && self.id.contains('/') && !self.id.contains("/build/host/fixtures/") {
            format!("vst3:{}", self.name)
        } else {
            self.id.clone()
        }
    }
}

/// A chain's plugin: what it is, and its helper once loaded.
#[derive(Clone)]
pub struct Session {
    pub plugin: PluginRef,
    pub parameters: Vec<Parameter>,
    pub latency: i64,
    handle: Arc<Mutex<Unit>>,
}

/// What a slot holds: a plugin in its helper, or an audio interface measured as one.
pub enum Unit {
    Plugin(Box<Plugin>),
    Interface(Hardware<Interface>),
}

impl Unit {
    fn processor(&mut self) -> &mut dyn Processor {
        match self {
            Unit::Plugin(p) => &mut **p,
            Unit::Interface(h) => h,
        }
    }

    fn shared(&self) -> &dyn Processor {
        match self {
            Unit::Plugin(p) => &**p,
            Unit::Interface(h) => h,
        }
    }
}

impl Processor for Unit {
    fn name(&self) -> String {
        self.shared().name()
    }

    fn latency(&self) -> i64 {
        self.shared().latency()
    }
    fn input_channels(&self) -> usize {
        self.shared().input_channels()
    }
    fn rate(&self) -> f64 {
        self.shared().rate()
    }
    fn block(&self) -> usize {
        self.shared().block()
    }
    fn channels(&self) -> usize {
        self.shared().channels()
    }
    fn realtime(&self) -> bool {
        self.shared().realtime()
    }
    fn prepare(&mut self, rate: f64, block: usize, channels: usize, realtime: bool) -> dyno_host::Result<()> {
        self.processor().prepare(rate, block, channels, realtime)
    }
    fn render(&mut self, input: &Audio, block: Option<usize>) -> dyno_host::Result<Audio> {
        self.processor().render(input, block)
    }
    fn render_timed(&mut self, input: &Audio, block: Option<usize>) -> dyno_host::Result<(Audio, Vec<f64>)> {
        self.processor().render_timed(input, block)
    }
    fn reset(&mut self) -> dyno_host::Result<()> {
        self.processor().reset()
    }
    fn warm_up(&mut self) -> dyno_host::Result<Option<Duration>> {
        self.processor().warm_up()
    }
}

/// Loads, prepares and warms up a plugin, and reads its parameters; with it, what the plugin will do by itself.
/// Run in the background.
pub fn open(plugin: PluginRef) -> Result<(Session, Receiver<Event>), String> {
    if let Some(name) = plugin.id.strip_prefix("hw:") {
        let hardware = Hardware::new(Interface::open(name, [0, 1], [0, 1])?)?;
        // An interface does nothing by itself: its events end at once.
        let (_, events) = std::sync::mpsc::channel();
        let latency = hardware.latency();
        let handle = Arc::new(Mutex::new(Unit::Interface(hardware)));
        return Ok((
            Session {
                plugin,
                parameters: vec![],
                latency,
                handle,
            },
            events,
        ));
    }
    let helper = find_helper().ok_or("dyno-host is not built: run ninja -C build/host")?;
    let mut loaded = Plugin::load(&helper, &plugin.id, RATE, BLOCK).map_err(|e| e.to_string())?;
    let events = loaded.take_events().ok_or("the plugin's events were already taken")?;
    loaded.prepare(RATE, BLOCK, 2, false).map_err(|e| e.to_string())?;
    if loaded.warm_up().map_err(|e| e.to_string())?.is_none() {
        return Err(format!(
            "{} stays silent: is it signed in, bypassed, or an instrument?",
            plugin.name
        ));
    }
    let (info, parameters) = loaded.describe().map_err(|e| e.to_string())?;
    let session = Session {
        // A plugin loaded by path is named by its file until it is loaded; then by its own name.
        plugin: PluginRef {
            name: info.name.clone(),
            ..plugin
        },
        parameters,
        latency: info.latency,
        handle: Arc::new(Mutex::new(Unit::Plugin(Box::new(loaded)))),
    };
    Ok((session, events))
}

/// Opens the plugin's own window, in its helper. Run in the background.
pub fn open_window(session: &Session) -> Result<(), String> {
    match &mut *session.handle.lock().map_err(|_| "the plugin's helper was lost")? {
        Unit::Plugin(plugin) => plugin.open_editor().map_err(|e| e.to_string()),
        Unit::Interface(_) => Err("an audio interface has no window of its own".into()),
    }
}

/// Sets a parameter to a normalised value and gives back what the plugin now says it is. Run in the background.
pub fn set(session: &Session, index: usize, value: f32) -> Result<(f32, String), String> {
    match &mut *session.handle.lock().map_err(|_| "the plugin's helper was lost")? {
        Unit::Plugin(plugin) => {
            let set = plugin.set_value_at(index, value).map_err(|e| e.to_string())?;
            Ok((set.value, set.text))
        }
        Unit::Interface(_) => Err("an audio interface has no parameters".into()),
    }
}

/// Each chain's plugins locked in order, as one series.
fn series(chain: &[Session]) -> Result<Series<MutexGuard<'_, Unit>>, String> {
    chain
        .iter()
        .map(|s| s.handle.lock().map_err(|_| "a plugin's helper was lost".to_string()))
        .collect::<Result<_, _>>()
        .map(Series)
}

/// Measures A's plugins in a row, and B's beside them when there are any; a null against the reference takes A
/// from B. Run in the background.
pub fn run(a: &[Session], b: Option<&[Session]>, request: &Request) -> Result<Measured, String> {
    if let Request::Null(null) = request
        && null.against == Against::Reference
    {
        let b = b.ok_or("choose a plugin for B to null A against")?;
        let (mut first, mut second) = (series(a)?, series(b)?);
        let (ours, theirs) = (first.name(), second.name());
        return null_pair(&mut first, &ours, &mut second, &theirs, null, RATE, &Limits::new())
            .map_err(|e| e.to_string());
    }

    let one = |chain: &[Session]| -> Result<Measured, String> {
        let mut chain = series(chain)?;
        let name = chain.name();
        measure(&mut chain, &name, request, RATE, &Limits::new()).map_err(|e| e.to_string())
    };
    let measured = one(a)?;
    Ok(match b {
        Some(b) => compare(measured, &one(b)?),
        None => measured,
    })
}

/// Every installed plugin, read without loading any. Run in the background.
pub fn library() -> Result<Vec<PluginRef>, String> {
    let helper = find_helper().ok_or("dyno-host is not built: run ninja -C build/host")?;
    let mut all: Vec<PluginRef> = dyno_host::list(&helper, None)
        .map_err(|e| e.to_string())?
        .iter()
        .map(PluginRef::from_listed)
        .collect();
    all.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.format.cmp(&b.format))
    });
    all.extend(dyno_hardware::interfaces().into_iter().map(|i| PluginRef {
        format: "hw".into(),
        id: format!("hw:{}", i.name),
        name: i.name,
    }));
    Ok(all)
}
