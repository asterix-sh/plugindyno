//! Plugin Dyno's window.

mod plot;
mod session;
mod theme;
mod workbench;

use std::borrow::Cow;

use gpui_kit::component::TitleBar;
use gpui_kit::{App, AssetSource, Bounds, SharedString, WindowBounds, WindowOptions, prelude::*, px, size};

use workbench::{OpenPalette, Workbench};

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
        cx.bind_keys([gpui_kit::KeyBinding::new("cmd-k", OpenPalette, Some("Workbench"))]);

        let bounds = Bounds::centered(None, size(px(1400.0), px(860.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workbench::new(window, cx))).detach_and_log_err(cx);

        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
