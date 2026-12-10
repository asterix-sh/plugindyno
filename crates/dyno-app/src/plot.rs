//! Draws a measurement's [`Figure`]: lines or bars over linear or log axes, a heat map, limits dashed, and what is out
//! of its limits marked in amber where it happened. Scroll to zoom, drag to pan, double-click to see it all, and a
//! cursor that reads every curve where it stands. Colours come from the theme by what each curve is.

use std::cell::Cell;
use std::rc::Rc;

use dyno_plot::{AxisKind, Figure, Role, Scale, thin};
use gpui_kit::component::{ActiveTheme, Theme};
use gpui_kit::{
    App, Bounds, ContentMask, Context, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    PathBuilder, Pixels, Point, Render, ScrollDelta, ScrollEvent, SharedString, Styled, TextAlign, TextRun, Window,
    canvas, div, fill, font, point, prelude::*, px, size,
};

const MARGIN_LEFT: f32 = 56.0;
const MARGIN_BOTTOM: f32 = 24.0;
const MARGIN_TOP: f32 = 22.0;
const MARGIN_RIGHT: f32 = 16.0;
const LABEL_SIZE: f32 = 11.0;

/// The colour of a curve by what it is. Parts (harmonics, bands) take turns through a few.
pub fn role_colour(role: Role, index: usize, theme: &Theme) -> Hsla {
    match role {
        Role::Plugin => theme.info,
        Role::Reference => theme.muted_foreground,
        Role::Input => {
            let mut c = theme.foreground;
            c.a = 0.35;
            c
        }
        Role::Difference => theme.success,
        Role::Part => {
            const PARTS: [u32; 6] = [0x5b97c9, 0x6fa86a, 0xb66dff, 0x40b0a6, 0xdc267f, 0x9aa0a6];
            gpui_kit::rgb(PARTS[index % PARTS.len()]).into()
        }
    }
}

pub struct PlotView {
    figure: Option<Rc<Figure>>,
    view: Scale,
    /// The y axis zoomed or fitted, when it is not the figure's own.
    y_view: Option<Scale>,
    cursor: Option<Point<Pixels>>,
    drag: Option<(Pixels, Scale)>,
    area: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl PlotView {
    pub fn new() -> Self {
        Self {
            figure: None,
            view: Scale::Linear { min: 0.0, max: 1.0 },
            y_view: None,
            cursor: None,
            drag: None,
            area: Rc::default(),
        }
    }

    /// Shows `figure`, keeping the zoom when it is the same picture measured again.
    pub fn set(&mut self, figure: Figure, cx: &mut Context<Self>) {
        let same = self
            .figure
            .as_ref()
            .is_some_and(|f| f.id == figure.id && f.x.kind == figure.x.kind);
        if !same {
            self.view = figure.x.view_scale();
            self.y_view = None;
        }
        self.figure = Some(Rc::new(figure));
        cx.notify();
    }

    /// Everything the figure holds, on both axes.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.view = self.full();
        self.y_view = None;
        cx.notify();
    }

    /// The y axis fitted to what the curves do in the part shown.
    pub fn fit_y(&mut self, cx: &mut Context<Self>) {
        let Some(figure) = &self.figure else { return };
        let (low, high) = (
            self.view.min().min(self.view.max()),
            self.view.min().max(self.view.max()),
        );
        let shown = figure
            .traces
            .iter()
            .flat_map(|t| t.xs.iter().zip(&t.ys))
            .filter(|(x, y)| (low..=high).contains(*x) && y.is_finite())
            .map(|(_, &y)| y);
        let (min, max) = shown.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| (lo.min(y), hi.max(y)));
        if min.is_finite() && max.is_finite() {
            let margin = ((max - min) * 0.08).max(0.1);
            self.y_view = Some(match figure.y.kind {
                AxisKind::Log => Scale::Log {
                    min: (min * 0.9).max(f64::MIN_POSITIVE),
                    max: max * 1.1,
                },
                AxisKind::Linear => Scale::Linear {
                    min: min - margin,
                    max: max + margin,
                },
            });
            cx.notify();
        }
    }

    /// Zooms to a tenth of the figure around `x`, where something was found.
    pub fn focus(&mut self, x: f64, cx: &mut Context<Self>) {
        let full = self.full();
        let u = full.to_unit(x);
        self.view = self.clamped(full.part(u - 0.05, u + 0.05));
        cx.notify();
    }

    fn full(&self) -> Scale {
        self.figure.as_ref().map_or(self.view, |f| f.x.scale())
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
        // With Option held the y axis zooms, around where the pointer is.
        if event.modifiers.alt
            && let (Some(figure), Some(area)) = (&self.figure, self.area.get())
        {
            let y = self.y_view.unwrap_or_else(|| figure.y.scale());
            let v = 1.0 - f64::from(f32::from(event.position.y - area.origin.y) / f32::from(area.size.height));
            self.y_view = Some(y.part(v - v * factor, v + (1.0 - v) * factor));
        } else {
            self.view = self.clamped(self.view.part(u - u * factor, u + (1.0 - u) * factor));
        }
        cx.notify();
    }

    fn on_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.click_count == 2 {
            self.view = self.full();
            self.y_view = None;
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
        let figure = self.figure.clone();
        let (view, y_view, cursor) = (self.view, self.y_view, self.cursor);
        let area = Rc::clone(&self.area);

        div()
            .id("plot")
            .size_full()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        if let Some(figure) = figure {
                            let y = y_view.unwrap_or_else(|| figure.y.scale());
                            paint(bounds, &figure, (view, y), cursor, &area, window, cx);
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

fn with_alpha(mut c: Hsla, a: f32) -> Hsla {
    c.a *= a;
    c
}

/// A value on an axis as text: frequencies as 20 and 2k, others with the axis's unit.
fn format_value(value: f64, unit: &str, digits: usize) -> String {
    match unit {
        "Hz" if value >= 1000.0 => format!("{:.*} kHz", digits.max(1), value / 1000.0),
        "Hz" => format!("{value:.digits$} Hz"),
        "" => format!("{value:.digits$}"),
        unit => format!("{value:.digits$} {unit}"),
    }
}

fn paint(
    bounds: Bounds<Pixels>,
    figure: &Figure,
    (view, y): (Scale, Scale),
    cursor: Option<Point<Pixels>>,
    area_cell: &Cell<Option<Bounds<Pixels>>>,
    window: &mut Window,
    cx: &mut App,
) {
    let theme = cx.theme().clone();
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
    let to_y = |v: f64| top + (1.0 - y.to_unit(v).clamp(-0.05, 1.05) as f32) * height;

    let (grid, quiet, ink, fault) = (theme.border, theme.muted_foreground, theme.foreground, theme.warning);
    let minor = with_alpha(grid, 0.5);

    // The axes' names, quietly, in the corners.
    let y_title = if figure.y.unit.is_empty() {
        figure.y.label.clone()
    } else {
        format!("{} ({})", figure.y.label, figure.y.unit)
    };
    label(
        &y_title,
        point(px(left), px(top - 18.0)),
        TextAlign::Left,
        quiet,
        window,
        cx,
    );

    if let Some(heat) = &figure.heat {
        paint_heat(heat, &view, &y, area, &theme, window);
    }

    let x_ticks = match figure.x.kind {
        AxisKind::Log => view.ticks(0),
        AxisKind::Linear => view.ticks(8),
    };
    for tick in x_ticks {
        let x = to_x(tick.value);
        let line = Bounds::new(point(px(x), area.origin.y), size(px(1.0), area.size.height));
        window.paint_quad(fill(line, if tick.major { grid } else { minor }));
        if tick.major {
            let text = match figure.x.kind {
                AxisKind::Log => tick.label.clone(),
                AxisKind::Linear if figure.x.unit.is_empty() => tick.label.clone(),
                AxisKind::Linear => format!("{} {}", tick.label, figure.x.unit),
            };
            let at = point(px(x), area.origin.y + area.size.height + px(6.0));
            label(&text, at, TextAlign::Center, quiet, window, cx);
        }
    }
    let y_ticks = match figure.y.kind {
        AxisKind::Log => y.ticks(0),
        AxisKind::Linear => y.ticks(6),
    };
    for tick in y_ticks.into_iter().filter(|t| t.major) {
        let yy = to_y(tick.value);
        window.paint_quad(fill(
            Bounds::new(point(area.origin.x, px(yy)), size(area.size.width, px(1.0))),
            grid,
        ));
        label(
            &tick.label,
            point(area.origin.x - px(8.0), px(yy - 7.0)),
            TextAlign::Right,
            quiet,
            window,
            cx,
        );
    }

    let mut part_index = 0;
    let colours: Vec<Hsla> = figure
        .traces
        .iter()
        .map(|t| {
            let c = role_colour(t.role, part_index, &theme);
            if t.role == Role::Part {
                part_index += 1;
            }
            c
        })
        .collect();

    window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
        for limit in &figure.limits {
            let (x0, x1, yy) = (to_x(limit.from), to_x(limit.to), to_y(limit.y));
            let mut dashes = PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(4.0)]);
            dashes.move_to(point(px(x0), px(yy)));
            dashes.line_to(point(px(x1), px(yy)));
            if let Ok(path) = dashes.build() {
                window.paint_path(path, with_alpha(fault, 0.7));
            }
        }

        // The plugin's own curve last, on top.
        let mut order: Vec<usize> = (0..figure.traces.len()).collect();
        order.sort_by_key(|&i| figure.traces[i].role == Role::Plugin);

        for i in order {
            let trace = &figure.traces[i];
            let colour = colours[i];
            if figure.bars {
                let bar = (width / trace.xs.len().max(1) as f32 * 0.5).clamp(2.0, 14.0);
                let base = to_y(y.min());
                for (&bx, &by) in trace.xs.iter().zip(&trace.ys).filter(|(_, v)| v.is_finite()) {
                    let (x, top_y) = (to_x(bx), to_y(by));
                    let rect = Bounds::new(
                        point(px(x - bar / 2.0), px(top_y)),
                        size(px(bar), px((base - top_y).max(1.0))),
                    );
                    window.paint_quad(fill(rect, colour));
                }
                continue;
            }

            let stroke = match trace.role {
                Role::Plugin => 2.0,
                Role::Input => 1.0,
                _ => 1.5,
            };
            let thinned = thin(&trace.xs, &trace.ys, &view, width.ceil() as usize);
            let mut path = PathBuilder::stroke(px(stroke));
            for (n, c) in thinned.iter().enumerate() {
                let x = px(left + c.x as f32);
                let first = point(x, px(to_y(c.first)));
                if n == 0 {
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
                window.paint_path(path, colour);
            }
        }
    });

    for m in &figure.marks {
        let (x, yy) = (to_x(m.x), to_y(m.y));
        if x < left || x > left + width {
            continue;
        }
        let colour = if m.fault { fault } else { ink };
        window.paint_quad(
            fill(
                Bounds::centered_at(point(px(x), px(yy)), size(px(12.0), px(12.0))),
                with_alpha(colour, 0.25),
            )
            .corner_radii(px(6.0)),
        );
        window.paint_quad(
            fill(
                Bounds::centered_at(point(px(x), px(yy)), size(px(7.0), px(7.0))),
                colour,
            )
            .corner_radii(px(3.5)),
        );
        let flip = x > left + width * 0.7;
        let at = point(px(if flip { x - 12.0 } else { x + 12.0 }), px(yy + 6.0));
        label(
            &m.label,
            at,
            if flip { TextAlign::Right } else { TextAlign::Left },
            colour,
            window,
            cx,
        );
    }

    if let Some(cursor) = cursor.filter(|c| area.contains(c)) {
        let at = view.from_unit(f64::from((f32::from(cursor.x) - left) / width));
        let x = to_x(at);
        window.paint_quad(fill(
            Bounds::new(point(px(x), area.origin.y), size(px(1.0), area.size.height)),
            with_alpha(ink, 0.25),
        ));

        let mut readout = format_value(at, &figure.x.unit, if figure.x.unit == "s" { 4 } else { 1 });
        for (trace, colour) in figure.traces.iter().zip(&colours).take(6) {
            if let Some((sx, sy)) = nearest(&trace.xs, &trace.ys, at) {
                let dot = Bounds::centered_at(point(px(to_x(sx)), px(to_y(sy))), size(px(6.0), px(6.0)));
                window.paint_quad(fill(dot, *colour).corner_radii(px(3.0)));
                readout.push_str(&format!("    {} {}", trace.name, format_value(sy, &figure.y.unit, 2)));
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

/// Each cell coloured from the panel's own colour, through blue, to amber at the top of its range.
fn paint_heat(
    heat: &dyno_plot::Heat,
    view: &Scale,
    y: &Scale,
    area: Bounds<Pixels>,
    theme: &Theme,
    window: &mut Window,
) {
    let (left, top) = (f32::from(area.origin.x), f32::from(area.origin.y));
    let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
    let edges = |values: &[f64], scale: &Scale, i: usize| -> (f64, f64) {
        let here = scale.to_unit(values[i]);
        let before = if i > 0 {
            (here + scale.to_unit(values[i - 1])) / 2.0
        } else {
            here - (scale.to_unit(values[(i + 1).min(values.len() - 1)]) - here) / 2.0
        };
        let after = if i + 1 < values.len() {
            (here + scale.to_unit(values[i + 1])) / 2.0
        } else {
            here + (here - before)
        };
        (before, after)
    };
    let (low, high) = (theme.sidebar, theme.warning);
    let mid = theme.info;
    for (row, _) in heat.ys.iter().enumerate() {
        let (y0, y1) = edges(&heat.ys, y, row);
        for (column, _) in heat.xs.iter().enumerate() {
            let value = heat.values[row * heat.xs.len() + column];
            if !value.is_finite() {
                continue;
            }
            let (x0, x1) = edges(&heat.xs, view, column);
            let t = ((value - heat.min) / (heat.max - heat.min)).clamp(0.0, 1.0) as f32;
            let colour = if t < 0.5 {
                mix(low, mid, t * 2.0)
            } else {
                mix(mid, high, (t - 0.5) * 2.0)
            };
            let rect = Bounds::new(
                point(px(left + x0 as f32 * width), px(top + (1.0 - y1 as f32) * height)),
                size(
                    px(((x1 - x0) as f32 * width).max(1.0)),
                    px(((y1 - y0) as f32 * height).max(1.0)),
                ),
            );
            window.paint_quad(fill(rect, colour));
        }
    }
}

fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    gpui_kit::Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
    .into()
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

fn label(text: &str, at: Point<Pixels>, align: TextAlign, colour: Hsla, window: &mut Window, cx: &mut App) {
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
