//! Plugin Dyno's window.

mod plot;
mod session;
mod theme;
mod workbench;

use std::borrow::Cow;

use gpui_kit::component::TitleBar;
use gpui_kit::{App, AssetSource, Bounds, SharedString, WindowBounds, WindowOptions, prelude::*, px, size};

use workbench::{
    ExportPicture, FitView, MeasureNow, OpenPalette, SaveReport, ShowAll, Tool1, Tool2, Tool3, Tool4, Tool5, Tool6,
    Tool7, Tool8, Tool9, Workbench,
};

// The Lucide icons the tools use, beyond the ones gpui-component bundles for itself.
gpui_kit_assets::icon_assets!(
    ToolIcons,
    [
        AudioWaveform,
        ChartColumn,
        ChartSpline,
        Gauge,
        Activity,
        Timer,
        CircleSlash,
        Cpu,
        AudioLines,
        Play,
        Copy,
        Layers,
        SlidersHorizontal,
        Power,
        PanelRight,
        PanelLeft,
        Settings,
        FileText,
        CircleAlert,
        Radio
    ]
);

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match ToolIcons.load(path)? {
            Some(found) => Ok(Some(found)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut all = ToolIcons.list(path)?;
        all.extend(gpui_kit::assets::Assets.list(path)?);
        Ok(all)
    }
}

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx: &mut App| {
        gpui_kit::init(cx);
        theme::apply(cx);
        let here = Some("Workbench");
        cx.bind_keys([
            gpui_kit::KeyBinding::new("cmd-k", OpenPalette, here),
            gpui_kit::KeyBinding::new("cmd-enter", MeasureNow, here),
            gpui_kit::KeyBinding::new("cmd-s", SaveReport, here),
            gpui_kit::KeyBinding::new("cmd-f", FitView, here),
            gpui_kit::KeyBinding::new("cmd-0", ShowAll, here),
            gpui_kit::KeyBinding::new("cmd-e", ExportPicture, here),
            gpui_kit::KeyBinding::new("cmd-1", Tool1, here),
            gpui_kit::KeyBinding::new("cmd-2", Tool2, here),
            gpui_kit::KeyBinding::new("cmd-3", Tool3, here),
            gpui_kit::KeyBinding::new("cmd-4", Tool4, here),
            gpui_kit::KeyBinding::new("cmd-5", Tool5, here),
            gpui_kit::KeyBinding::new("cmd-6", Tool6, here),
            gpui_kit::KeyBinding::new("cmd-7", Tool7, here),
            gpui_kit::KeyBinding::new("cmd-8", Tool8, here),
            gpui_kit::KeyBinding::new("cmd-9", Tool9, here),
        ]);

        let bounds = Bounds::centered(None, size(px(1400.0), px(860.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui_kit::TitlebarOptions {
                title: Some("Plugin Dyno".into()),
                ..TitleBar::title_bar_options()
            }),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workbench::new(window, cx))).detach_and_log_err(cx);

        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
