//! A plot of curves over one axis, drawn from dyno-plot's model: linear or log axes, any number of series, limit
//! lines, and faults marked where they happened. Scroll to zoom, drag to pan, double-click to see it all, and a
//! cursor that reads every series where it stands.

use std::cell::Cell;
use std::rc::Rc;

use dyno_plot::{Scale, thin};
use gpui_kit::component::ActiveTheme;
use gpui_kit::{
    App, Bounds, ContentMask, Context, Hsla as Colour, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, PathBuilder, Pixels, Point, Render, ScrollDelta, ScrollEvent, SharedString, Styled, TextAlign,
    TextRun, Window, canvas, div, fill, font, point, prelude::*, px, size,
};

const MARGIN_LEFT: f32 = 52.0;
const MARGIN_BOTTOM: f32 = 24.0;
const MARGIN_TOP: f32 = 12.0;
const MARGIN_RIGHT: f32 = 16.0;
const LABEL_SIZE: f32 = 11.0;

pub struct Series {
    pub name: SharedString,
    pub colour: Colour,
    pub width: f32,
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
}

/// A horizontal line that marks a limit.
pub struct LimitLine {
    pub y: f64,
    pub from: f64,
    pub to: f64,
}

/// A fault, drawn where it happened with what it was.
pub struct Fault {
    pub x: f64,
    pub y: f64,
    pub label: SharedString,
}

#[derive(Clone, Copy)]
pub enum Units {
    Seconds,
}

pub struct PlotData {
    pub series: Vec<Series>,
    pub limits: Vec<LimitLine>,
    pub faults: Vec<Fault>,
    /// Everything there is: the furthest a view can zoom out.
    pub x: Scale,
    /// What is shown first.
    pub view: Scale,
    pub y: Scale,
    pub x_units: Units,
    pub y_unit: &'static str,
}

pub struct PlotView {
    data: Option<Rc<PlotData>>,
    view: Scale,
    cursor: Option<Point<Pixels>>,
    drag: Option<(Pixels, Scale)>,
    area: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl PlotView {
    pub fn new() -> Self {
        Self {
            data: None,
            view: Scale::Linear { min: 0.0, max: 1.0 },
            cursor: None,
            drag: None,
            area: Rc::default(),
        }
    }

    pub fn set(&mut self, data: PlotData, cx: &mut Context<Self>) {
        self.view = data.view;
        self.data = Some(Rc::new(data));
        cx.notify();
    }

    fn full(&self) -> Scale {
        self.data.as_ref().map_or(self.view, |d| d.x)
    }

    /// Keeps a view inside the data and no wider than it.
    fn clamped(&self, view: Scale) -> Scale {
        let full = self.full();
        let (mut a, mut b) = (full.to_unit(view.min()), full.to_unit(view.max()));
        if b - a >= 1.0 {
            return full;
        }
        if a < 0.0 {
            b -= a;
            a = 0.0;
        }
        if b > 1.0 {
            a -= b - 1.0;
            b = 1.0;
        }
        full.part(a, b)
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
            self.view = self.full();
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
        let data = self.data.clone();
        let (view, cursor) = (self.view, self.cursor);
        let area = Rc::clone(&self.area);

        div()
            .id("plot")
            .size_full()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        if let Some(data) = data {
                            paint(bounds, &data, view, cursor, &area, window, cx);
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
            }))
    }
}

fn paint(
    bounds: Bounds<Pixels>,
    data: &PlotData,
    view: Scale,
    cursor: Option<Point<Pixels>>,
    area_cell: &Cell<Option<Bounds<Pixels>>>,
    window: &mut Window,
    cx: &mut App,
) {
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
    let y = data.y;
    let to_x = |v: f64| left + view.to_unit(v) as f32 * width;
    let to_y = |v: f64| top + (1.0 - y.to_unit(v) as f32) * height;

    let (grid, label_colour, ink, fault) = {
        let t = cx.theme();
        (t.border, t.muted_foreground, t.foreground, t.warning)
    };
    let mut minor = grid;
    minor.a *= 0.5;

    let x_ticks = match data.x_units {
        Units::Seconds => view.ticks(8),
    };
    for tick in x_ticks {
        let x = to_x(tick.value);
        let line = Bounds::new(point(px(x), area.origin.y), size(px(1.0), area.size.height));
        window.paint_quad(fill(line, if tick.major { grid } else { minor }));
        if tick.major {
            let text = match data.x_units {
                Units::Seconds => format!("{} s", tick.label),
            };
            let at = point(px(x), area.origin.y + area.size.height + px(6.0));
            label(&text, at, TextAlign::Center, label_colour, window, cx);
        }
    }
    for tick in y.ticks(6) {
        let yy = to_y(tick.value);
        window.paint_quad(fill(
            Bounds::new(point(area.origin.x, px(yy)), size(area.size.width, px(1.0))),
            grid,
        ));
        let text = format!("{} {}", tick.label, data.y_unit);
        label(
            &text,
            point(area.origin.x - px(8.0), px(yy - 7.0)),
            TextAlign::Right,
            label_colour,
            window,
            cx,
        );
    }

    window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
        for limit in &data.limits {
            let (x0, x1, yy) = (to_x(limit.from), to_x(limit.to), to_y(limit.y));
            let mut dashes = PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(4.0)]);
            dashes.move_to(point(px(x0), px(yy)));
            dashes.line_to(point(px(x1), px(yy)));
            if let Ok(path) = dashes.build() {
                let mut c = fault;
                c.a = 0.7;
                window.paint_path(path, c);
            }
        }

        for series in data.series.iter().rev() {
            let thinned = thin(&series.xs, &series.ys, &view, width.ceil() as usize);
            let mut path = PathBuilder::stroke(px(series.width));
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
                window.paint_path(path, series.colour);
            }
        }
    });

    for f in &data.faults {
        let (x, yy) = (to_x(f.x), to_y(f.y));
        if x < left || x > left + width {
            continue;
        }
        let mut halo = fault;
        halo.a = 0.25;
        window.paint_quad(
            fill(
                Bounds::centered_at(point(px(x), px(yy)), size(px(12.0), px(12.0))),
                halo,
            )
            .corner_radii(px(6.0)),
        );
        window.paint_quad(
            fill(Bounds::centered_at(point(px(x), px(yy)), size(px(7.0), px(7.0))), fault).corner_radii(px(3.5)),
        );
        let flip = x > left + width * 0.7;
        let at = point(px(if flip { x - 12.0 } else { x + 12.0 }), px(yy + 6.0));
        label(
            &f.label,
            at,
            if flip { TextAlign::Right } else { TextAlign::Left },
            fault,
            window,
            cx,
        );
    }

    if let Some(cursor) = cursor.filter(|c| area.contains(c)) {
        let at = view.from_unit(f64::from((f32::from(cursor.x) - left) / width));
        let x = to_x(at);
        let mut line = ink;
        line.a = 0.25;
        window.paint_quad(fill(
            Bounds::new(point(px(x), area.origin.y), size(px(1.0), area.size.height)),
            line,
        ));

        let mut readout = match data.x_units {
            Units::Seconds => format!("{at:.4} s"),
        };
        for series in &data.series {
            if let Some((sx, sy)) = nearest(&series.xs, &series.ys, at) {
                let dot = Bounds::centered_at(point(px(to_x(sx)), px(to_y(sy))), size(px(6.0), px(6.0)));
                window.paint_quad(fill(dot, series.colour).corner_radii(px(3.0)));
                readout.push_str(&format!("    {} {:+.2} {}", series.name, sy, data.y_unit));
            }
        }
        let flip = x > left + width * 0.6;
        let at = point(px(if flip { x - 10.0 } else { x + 10.0 }), area.origin.y + px(4.0));
        label(
            &readout,
            at,
            if flip { TextAlign::Right } else { TextAlign::Left },
            ink,
            window,
            cx,
        );
    }
}

fn nearest(xs: &[f64], ys: &[f64], x: f64) -> Option<(f64, f64)> {
    let i = xs.partition_point(|&v| v < x);
    [i.checked_sub(1), Some(i)]
        .into_iter()
        .flatten()
        .filter(|&j| j < xs.len() && ys[j].is_finite())
        .min_by(|&a, &b| (xs[a] - x).abs().total_cmp(&(xs[b] - x).abs()))
        .map(|j| (xs[j], ys[j]))
}

fn label(text: &str, at: Point<Pixels>, align: TextAlign, colour: Colour, window: &mut Window, cx: &mut App) {
    let run = TextRun {
        len: text.len(),
        font: font(".SystemUIFont"),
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
