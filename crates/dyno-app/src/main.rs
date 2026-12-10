//! Plugin Dyno's window. For now the plot that later windows are built from: two curves of 100,000 points each on a
//! log-frequency axis, thinned to a column a pixel, with a cursor and its readout. Scroll to zoom, drag to pan,
//! double-click to see it all.

mod look;
mod plot;

use std::borrow::Cow;

use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};

use plot::{Curve, PlotView};

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let fonts = vec![
            Cow::Borrowed(include_bytes!("../../../assets/fonts/figtree/Figtree-Regular.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/figtree/Figtree-Medium.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/figtree/Figtree-SemiBold.ttf").as_slice()),
        ];
        cx.text_system().add_fonts(fonts).expect("Figtree loads");

        let curves = vec![
            Curve::new("measured", look::BLUE, demo_response(100_000, true)),
            Curve::new("reference", look::SOFT_BLUE, demo_response(100_000, false)),
        ];

        let bounds = Bounds::centered(None, size(px(1100.0), px(680.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Plugin Dyno".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| cx.new(|_| PlotView::new(curves)),
        )
        .detach_and_log_err(cx);

        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

/// A made-up frequency response, dense and log-spaced from 10 Hz to 24 kHz, standing in for a measurement until
/// there are measurements: a low shelf, a presence bell and a top roll-off, with a measurement's fine noise.
fn demo_response(points: usize, noisy: bool) -> (Vec<f64>, Vec<f64>) {
    let (lo, hi) = (10f64, 24_000f64);
    let mut state = 0x9e37_79b9_u32;
    let xs: Vec<f64> = (0..points)
        .map(|i| lo * (hi / lo).powf(i as f64 / (points - 1) as f64))
        .collect();
    let ys = xs
        .iter()
        .map(|&f| {
            let octaves = |centre: f64| (f / centre).log2();
            let shelf = 3.0 / (1.0 + (f / 120.0).powi(2));
            let bell = 4.5 * (-octaves(3200.0).powi(2) / 0.5).exp();
            let roll = -10.0 * (1.0 / (1.0 + (14_000.0 / f).powi(4)));
            let noise = if noisy {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state as f64 / u32::MAX as f64 - 0.5) * 0.6
            } else {
                0.0
            };
            shelf + bell + roll + noise + if noisy { 0.0 } else { -0.8 }
        })
        .collect();
    (xs, ys)
}
