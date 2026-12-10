use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use dyno_plot::{Scale, thin};
use gpui::{
    App, Bounds, ContentMask, Context, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    PathBuilder, Pixels, Point, Render, ScrollDelta, ScrollEvent, SharedString, Styled, TextAlign, TextRun, Window,
    canvas, div, fill, font, point, prelude::*, px, size,
};

use crate::look::{self, colour};

const MARGIN_LEFT: f32 = 44.0;
const MARGIN_BOTTOM: f32 = 26.0;
const MARGIN_TOP: f32 = 8.0;
const MARGIN_RIGHT: f32 = 12.0;
const LABEL_SIZE: f32 = 11.0;

pub struct Curve {
    pub name: SharedString,
    pub colour: u32,
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
}

impl Curve {
    pub fn new(name: &'static str, colour: u32, (xs, ys): (Vec<f64>, Vec<f64>)) -> Self {
        Self {
            name: name.into(),
            colour,
            xs,
            ys,
        }
    }

    /// The point nearest `x`.
    fn at(&self, x: f64) -> Option<(f64, f64)> {
        let i = self.xs.partition_point(|&v| v < x);
        [i.checked_sub(1), Some(i)]
            .into_iter()
            .flatten()
            .filter(|&j| j < self.xs.len())
            .min_by(|&a, &b| (self.xs[a] - x).abs().total_cmp(&(self.xs[b] - x).abs()))
            .map(|j| (self.xs[j], self.ys[j]))
    }
}

/// How long painting the plot takes, written to stderr now and then, to show it keeps up while dragged.
#[derive(Default)]
struct PaintTimes {
    count: u32,
    total: Duration,
    worst: Duration,
    columns: usize,
}

pub struct PlotView {
    curves: Rc<Vec<Curve>>,
    full: Scale,
    view: Scale,
    y: Scale,
    cursor: Option<Point<Pixels>>,
    drag: Option<(Pixels, Scale)>,
    area: Rc<Cell<Option<Bounds<Pixels>>>>,
    times: Rc<RefCell<PaintTimes>>,
}

impl PlotView {
    pub fn new(curves: Vec<Curve>) -> Self {
        let full = Scale::Log {
            min: 10.0,
            max: 24_000.0,
        };
        Self {
            curves: Rc::new(curves),
            full,
            view: full,
            y: Scale::Linear { min: -15.0, max: 9.0 },
            cursor: None,
            drag: None,
            area: Rc::default(),
            times: Rc::default(),
        }
    }

    /// Keeps a view inside the data and no wider than it.
    fn clamped(&self, view: Scale) -> Scale {
        let (mut a, mut b) = (self.full.to_unit(view.min()), self.full.to_unit(view.max()));
        if b - a >= 1.0 {
            return self.full;
        }
        if a < 0.0 {
            b -= a;
            a = 0.0;
        }
        if b > 1.0 {
            a -= b - 1.0;
            b = 1.0;
        }
        self.full.part(a, b)
    }

    fn unit_at(&self, position: Point<Pixels>) -> Option<f64> {
        let area = self.area.get()?;
        Some(f64::from(
            f32::from(position.x - area.origin.x) / f32::from(area.size.width),
        ))
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(u) = self.unit_at(event.position) else { return };
        let dy = match event.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y) as f64,
            ScrollDelta::Lines(l) => l.y as f64 * 20.0,
        };
        let factor = (-dy * 0.004).exp();
        self.view = self.clamped(self.view.part(u - u * factor, u + (1.0 - u) * factor));
        cx.notify();
    }

    fn on_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.click_count == 2 {
            self.view = self.full;
        } else {
            self.drag = Some((event.position.x, self.view));
        }
        cx.notify();
    }

    fn on_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.cursor = Some(event.position);
        if let (Some((x0, start)), Some(area)) = (self.drag, self.area.get())
            && event.dragging()
        {
            let du = f64::from(f32::from(event.position.x - x0) / f32::from(area.size.width));
            self.view = self.clamped(start.part(-du, 1.0 - du));
        }
        cx.notify();
    }
}

impl Render for PlotView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let curves = Rc::clone(&self.curves);
        let (view, y, cursor) = (self.view, self.y, self.cursor);
        let area_cell = Rc::clone(&self.area);
        let times = Rc::clone(&self.times);

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(colour(look::PAPER))
            .text_color(colour(look::INK))
            .font_family(look::FONT)
            .p_5()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_3()
                    .child(div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child("Plugin Dyno"))
                    .child(div().text_sm().text_color(colour(look::QUIET)).child(
                        "Frequency response. Two curves of 100,000 points: scroll to zoom, drag to pan, double-click to see all.",
                    )),
            )
            .child(
                div()
                    .id("plot")
                    .flex_1()
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, cx| {
                                let started = Instant::now();
                                let columns = paint_plot(bounds, &curves, view, y, cursor, &area_cell, window, cx);
                                let took = started.elapsed();
                                let mut t = times.borrow_mut();
                                t.count += 1;
                                t.total += took;
                                t.worst = t.worst.max(took);
                                t.columns = columns;
                                if t.count == 120 {
                                    eprintln!(
                                        "paint: {:.2} ms on average, {:.2} ms at worst, over {} frames, {} columns a curve",
                                        t.total.as_secs_f64() * 1000.0 / t.count as f64,
                                        t.worst.as_secs_f64() * 1000.0,
                                        t.count,
                                        t.columns
                                    );
                                    *t = PaintTimes::default();
                                }
                            },
                        )
                        .size_full(),
                    )
                    .on_scroll(cx.listener(Self::on_scroll))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
                    .on_mouse_move(cx.listener(Self::on_move))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered {
                            this.cursor = None;
                            cx.notify();
                        }
                    })),
            )
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_plot(
    bounds: Bounds<Pixels>,
    curves: &[Curve],
    view: Scale,
    y: Scale,
    cursor: Option<Point<Pixels>>,
    area_cell: &Cell<Option<Bounds<Pixels>>>,
    window: &mut Window,
    cx: &mut App,
) -> usize {
    let area = Bounds {
        origin: point(bounds.origin.x + px(MARGIN_LEFT), bounds.origin.y + px(MARGIN_TOP)),
        size: size(
            bounds.size.width - px(MARGIN_LEFT + MARGIN_RIGHT),
            bounds.size.height - px(MARGIN_TOP + MARGIN_BOTTOM),
        ),
    };
    area_cell.set(Some(area));

    let (left, top) = (f32::from(area.origin.x), f32::from(area.origin.y));
    let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
    let to_x = |v: f64| left + view.to_unit(v) as f32 * width;
    let to_y = |v: f64| top + (1.0 - y.to_unit(v) as f32) * height;

    let border = colour(look::BORDER);
    let quiet = colour(look::QUIET);
    let mut minor = border;
    minor.a = 0.5;

    for tick in view.ticks(0) {
        let x = to_x(tick.value);
        window.paint_quad(fill(
            Bounds::new(point(px(x), area.origin.y), size(px(1.0), area.size.height)),
            if tick.major { border } else { minor },
        ));
        if tick.major {
            label(
                &tick.label,
                point(px(x), area.origin.y + area.size.height + px(6.0)),
                TextAlign::Center,
                quiet,
                window,
                cx,
            );
        }
    }
    for tick in y.ticks(6) {
        let yy = to_y(tick.value);
        window.paint_quad(fill(
            Bounds::new(point(area.origin.x, px(yy)), size(area.size.width, px(1.0))),
            border,
        ));
        label(
            &format!("{} dB", tick.label),
            point(area.origin.x - px(6.0), px(yy - 7.0)),
            TextAlign::Right,
            quiet,
            window,
            cx,
        );
    }

    let mut columns = 0;
    window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
        for curve in curves {
            let thinned = thin(&curve.xs, &curve.ys, &view, width.ceil() as usize);
            columns = columns.max(thinned.len());
            let mut path = PathBuilder::stroke(px(1.5));
            for (i, c) in thinned.iter().enumerate() {
                let x = px(left + c.x as f32);
                let first = point(x, px(to_y(c.first)));
                if i == 0 {
                    path.move_to(first);
                } else {
                    path.line_to(first);
                }
                if c.min != c.max {
                    path.line_to(point(x, px(to_y(c.min))));
                    path.line_to(point(x, px(to_y(c.max))));
                }
                path.line_to(point(x, px(to_y(c.last))));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, colour(curve.colour));
            }
        }
    });

    if let Some(cursor) = cursor.filter(|c| area.contains(c)) {
        let frequency = view.from_unit(f64::from((f32::from(cursor.x) - left) / width));
        let x = to_x(frequency);
        let mut line = colour(look::INK);
        line.a = 0.35;
        window.paint_quad(fill(
            Bounds::new(point(px(x), area.origin.y), size(px(1.0), area.size.height)),
            line,
        ));

        let mut readout = hertz(frequency);
        for curve in curves {
            if let Some((fx, fy)) = curve.at(frequency) {
                let dot = Bounds::centered_at(point(px(to_x(fx)), px(to_y(fy))), size(px(6.0), px(6.0)));
                window.paint_quad(fill(dot, colour(curve.colour)).corner_radii(px(3.0)));
                readout.push_str(&format!("    {} {:+.2} dB", curve.name, fy));
            }
        }
        let flip = x > left + width * 0.6;
        let at = point(px(if flip { x - 10.0 } else { x + 10.0 }), area.origin.y + px(6.0));
        label(
            &readout,
            at,
            if flip { TextAlign::Right } else { TextAlign::Left },
            colour(look::INK),
            window,
            cx,
        );
    }

    columns
}

fn hertz(value: f64) -> String {
    if value >= 1000.0 {
        format!("{:.2} kHz", value / 1000.0)
    } else {
        format!("{value:.1} Hz")
    }
}

fn label(text: &str, at: Point<Pixels>, align: TextAlign, colour: Hsla, window: &mut Window, cx: &mut App) {
    let run = TextRun {
        len: text.len(),
        font: font(look::FONT),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(SharedString::from(text.to_owned()), px(LABEL_SIZE), &[run], None);
    let origin = match align {
        TextAlign::Center => point(at.x - line.width / 2.0, at.y),
        TextAlign::Right => point(at.x - line.width, at.y),
        _ => at,
    };
    let _ = line.paint(origin, px(LABEL_SIZE * 1.3), TextAlign::Left, None, window, cx);
}
