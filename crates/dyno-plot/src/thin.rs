use crate::Scale;

/// What one pixel column of a curve holds: where it enters, its lowest and highest, and where it leaves. Drawn as
/// first, then low and high, then last, it looks exactly like every point drawn, at a cost set by the width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    /// The column's centre, 0 to `width`.
    pub x: f64,
    pub first: f64,
    pub min: f64,
    pub max: f64,
    pub last: f64,
}

/// Thins a curve (`xs` rising) to at most one column per pixel of `width`, over the part of it `scale` shows. With
/// fewer points than pixels, every point keeps its own column.
pub fn thin(xs: &[f64], ys: &[f64], scale: &Scale, width: usize) -> Vec<Column> {
    assert_eq!(xs.len(), ys.len());
    let width = width.max(1);
    let mut columns: Vec<Column> = Vec::with_capacity(width.min(xs.len()));
    let mut current: Option<(usize, Column)> = None;

    // One point either side of the view, so lines run to its edges.
    let start = xs.partition_point(|&x| x < scale.min()).saturating_sub(1);
    let end = (xs.partition_point(|&x| x <= scale.max()) + 1).min(xs.len());

    for i in start..end {
        let (x, y) = (xs[i], ys[i]);
        if !y.is_finite() {
            continue;
        }
        let px = scale.to_unit(x) * width as f64;
        let slot = px.floor() as i64;
        let slot = slot.clamp(-1, width as i64) as usize;

        match &mut current {
            Some((s, column)) if *s == slot => {
                column.min = column.min.min(y);
                column.max = column.max.max(y);
                column.last = y;
            }
            _ => {
                if let Some((_, done)) = current.take() {
                    columns.push(done);
                }
                current = Some((
                    slot,
                    Column {
                        x: px,
                        first: y,
                        min: y,
                        max: y,
                        last: y,
                    },
                ));
            }
        }
    }

    columns.extend(current.map(|(_, c)| c));
    columns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_points_become_one_column_a_pixel_keeping_extremes() {
        let xs: Vec<f64> = (0..100_000).map(|i| i as f64).collect();
        let ys: Vec<f64> = (0..100_000)
            .map(|i| if i == 54_321 { 9.0 } else { (i % 7) as f64 })
            .collect();
        let columns = thin(
            &xs,
            &ys,
            &Scale::Linear {
                min: 0.0,
                max: 100_000.0,
            },
            1000,
        );
        assert_eq!(columns.len(), 1000);
        assert_eq!(columns.iter().map(|c| c.max).fold(0.0, f64::max), 9.0);
        assert_eq!(columns[543].max, 9.0);
    }

    #[test]
    fn few_points_keep_their_own_columns() {
        let xs = [1.0, 10.0, 100.0];
        let ys = [1.0, 2.0, 3.0];
        let columns = thin(&xs, &ys, &Scale::Log { min: 1.0, max: 100.0 }, 800);
        assert_eq!(columns.len(), 3);
        assert_eq!(columns[1].x, 400.0);
    }

    #[test]
    fn the_view_takes_one_point_either_side() {
        let xs: Vec<f64> = (0..10).map(f64::from).collect();
        let ys = xs.clone();
        let columns = thin(&xs, &ys, &Scale::Linear { min: 3.5, max: 5.5 }, 100);
        assert_eq!(columns.first().unwrap().first, 3.0);
        assert_eq!(columns.last().unwrap().last, 6.0);
    }

    #[test]
    fn gaps_in_the_data_are_skipped() {
        let columns = thin(
            &[0.0, 1.0, 2.0],
            &[0.0, f64::NAN, 2.0],
            &Scale::Linear { min: 0.0, max: 2.0 },
            10,
        );
        assert_eq!(columns.len(), 2);
    }
}
