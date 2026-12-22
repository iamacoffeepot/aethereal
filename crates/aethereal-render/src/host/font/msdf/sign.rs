//! Sign correction, as msdfgen's `distanceSignCorrection`: each texel's centre is tested against the outline by the
//! nonzero rule, and a texel whose median distance says otherwise has its three channels' signs turned. So a field is
//! inside exactly where the glyph is at every texel's centre, whatever the contours' winding or overlaps.

use super::Grid;
use super::colour::Coloured;
use super::geometry::{Edge, Point};
use aethereal_math::QuadraticBezier;

/// Where a contour crosses a row, and which way: `1` going up, `-1` going down.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Crossing {
    x: f64,
    winding: i32,
}

/// One y-monotonic piece of an edge, pre-split once before scanning rows so each row skips spans outside `[min_y, max_y)`.
#[derive(Debug, Clone, Copy)]
enum Span {
    Line { start: Point, end: Point, min_y: f64, max_y: f64, rising: bool },
    Quadratic { curve: QuadraticBezier, min_y: f64, max_y: f64, rising: bool },
}

/// How a texel's sign compared with the outline's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sign {
    /// Its median agreed.
    Kept,
    /// Its median disagreed, and was turned.
    Turned,
    /// Its median was exactly on the edge, and is decided by its neighbours.
    Undecided,
}

/// Turns the sign of each texel of `field` whose median disagrees with whether its centre is inside `edges`.
pub fn correct(field: &mut [[f64; 3]], grid: Grid, edges: &[Coloured]) {
    let spans = prepare_spans(edges.iter().map(|coloured| coloured.edge));
    let mut signs = vec![Sign::Kept; field.len()];
    let mut undecided = false;
    let mut row_crossings = Vec::new();
    for row in 0..grid.height {
        let y = grid.centre(0, row).y;
        collect_crossings(&spans, y, &mut row_crossings);
        row_crossings.sort_unstable_by(|a, b| a.x.total_cmp(&b.x));
        let mut winding_right: i32 = row_crossings.iter().map(|crossing| crossing.winding).sum();
        let mut cursor = 0_usize;
        for column in 0..grid.width {
            let x = grid.centre(column, row).x;
            while cursor < row_crossings.len() && row_crossings[cursor].x <= x {
                winding_right -= row_crossings[cursor].winding;
                cursor += 1;
            }
            let inside = winding_right != 0;
            let index = row * grid.width + column;
            let median = median(field[index]);
            signs[index] = if median == 0.0 {
                undecided = true;
                Sign::Undecided
            } else if (median > 0.0) == inside {
                Sign::Kept
            } else {
                field[index] = field[index].map(|distance| -distance);
                Sign::Turned
            };
        }
    }

    // A texel on the edge takes its neighbours' side, so a field turned whole leaves no texel unturned in it.
    if !undecided {
        return;
    }
    for row in 0..grid.height {
        for column in 0..grid.width {
            let index = row * grid.width + column;
            if signs[index] != Sign::Undecided {
                continue;
            }
            let neighbours = [
                column.checked_sub(1).map(|left| row * grid.width + left),
                (column + 1 < grid.width).then_some(index + 1),
                row.checked_sub(1).map(|above| above * grid.width + column),
                (row + 1 < grid.height).then_some(index + grid.width),
            ];
            let vote: i32 = neighbours
                .into_iter()
                .flatten()
                .map(|neighbour| match signs[neighbour] {
                    Sign::Kept => 1,
                    Sign::Turned => -1,
                    Sign::Undecided => 0,
                })
                .sum();
            if vote < 0 {
                field[index] = field[index].map(|distance| -distance);
            }
        }
    }
}

/// Whether `at` is inside `edges`, by the nonzero rule.
#[cfg(test)]
pub fn inside(edges: &[Coloured], at: Point) -> bool {
    let spans = prepare_spans(edges.iter().map(|coloured| coloured.edge));
    let mut row_crossings = Vec::new();
    collect_crossings(&spans, at.y, &mut row_crossings);
    row_crossings.iter().filter(|crossing| crossing.x > at.x).map(|crossing| crossing.winding).sum::<i32>() != 0
}

/// The median of three values.
pub fn median([a, b, c]: [f64; 3]) -> f64 {
    a.min(b).max(a.max(b).min(c))
}

/// Pre-splits `edges` into y-monotonic spans, discarding horizontal segments that never cross any row.
fn prepare_spans(edges: impl Iterator<Item = Edge>) -> Vec<Span> {
    let mut spans = Vec::new();
    for edge in edges {
        match edge {
            Edge::Line([start, end]) => {
                if start.y != end.y {
                    let rising = end.y > start.y;
                    let (min_y, max_y) = if rising {
                        (start.y, end.y)
                    } else {
                        (end.y, start.y)
                    };
                    spans.push(Span::Line { start, end, min_y, max_y, rising });
                }
            }
            Edge::Quadratic([start, control, end]) => {
                let curve = QuadraticBezier::new(start.array(), control.array(), end.array());
                if let Some(turn) = curve.y_extremum() {
                    let (first, second) = curve.split(turn);
                    push_quadratic_span(&mut spans, first);
                    push_quadratic_span(&mut spans, second);
                } else {
                    push_quadratic_span(&mut spans, curve);
                }
            }
        }
    }

    spans
}

/// Pushes one y-monotonic quadratic curve span when its endpoints differ in `y`.
fn push_quadratic_span(spans: &mut Vec<Span>, curve: QuadraticBezier) {
    let (start_y, end_y) = (curve.start[1], curve.end[1]);
    if start_y == end_y {
        return;
    }
    let rising = end_y > start_y;
    let (min_y, max_y) = if rising {
        (start_y, end_y)
    } else {
        (end_y, start_y)
    };
    spans.push(Span::Quadratic { curve, min_y, max_y, rising });
}

/// Collects every crossing of `spans` with the horizontal row at `y` into `crossings`.
fn collect_crossings(spans: &[Span], y: f64, crossings: &mut Vec<Crossing>) {
    crossings.clear();
    for &span in spans {
        match span {
            Span::Line { start, end, min_y, max_y, rising } => {
                if y < min_y || y >= max_y {
                    continue;
                }
                let along = ((y - start.y) / (end.y - start.y)).clamp(0.0, 1.0);
                let x = start.x + (end.x - start.x) * along;
                let winding = if rising {
                    1
                } else {
                    -1
                };
                crossings.push(Crossing { x, winding });
            }
            Span::Quadratic { curve, min_y, max_y, rising } => {
                if y < min_y || y >= max_y {
                    continue;
                }
                crossings.push(cross_quadratic(curve, y, rising));
            }
        }
    }
}

/// Where a y-monotonic quadratic curve known to span `[min_y, max_y)` crosses the row at `y`.
fn cross_quadratic(curve: QuadraticBezier, y: f64, rising: bool) -> Crossing {
    let [start_y, control_y, end_y] = [curve.start[1], curve.control[1], curve.end[1]];
    let bend = start_y - 2.0 * control_y + end_y;
    let slope = 2.0 * (control_y - start_y);
    let offset = start_y - y;
    let along = if bend.abs() < 1e-12 {
        -offset / slope
    } else {
        let root = (slope * slope - 4.0 * bend * offset).max(0.0).sqrt();
        let first = (-slope + root) / (2.0 * bend);
        let second = (-slope - root) / (2.0 * bend);
        let outside = |along: f64| (along.clamp(0.0, 1.0) - along).abs();
        if outside(first) <= outside(second) {
            first
        } else {
            second
        }
    };

    let along = along.clamp(0.0, 1.0);
    let x = curve.point(along)[0];
    let winding = if rising {
        1
    } else {
        -1
    };
    Crossing { x, winding }
}
