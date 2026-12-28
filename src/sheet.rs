//! An open book in space: one camera, one fold, and a sheet of paper on each
//! side of it.
//!
//! Paper bends and twists, but it doesn't stretch. So a page is described by
//! the directions in which it runs away from the fold, and any shape that would
//! need other lengths is held back. The shape is searched whose picture has the
//! page's edges and its printed lines where the photo has them. Unrolling it
//! gives letters their true width too, also in the steep part beside the fold.

use crate::{
    book::far,
    imaging::{self, Point},
};

/// Points across a sheet, closer together at the fold.
const ACROSS: usize = 30;
/// Rows of points on a sheet while searching.
const ROWS: usize = 20;
/// Knots of the direction, from the fold to the outer edge.
const KNOTS: usize = 7;
/// The direction changes from top to bottom like a parabola.
const DOWN: usize = 3;
/// Camera, sizes and the fold: `Shape` says which is which.
const COMMON: usize = 10;
const SIDE: usize = 2 * DOWN * KNOTS;
const ALL: usize = COMMON + 2 * SIDE;
/// Distance of the lens for phones, in longest sides of the photo.
const FOCAL: f64 = 0.751;
/// Points that are kept of each printed line.
const PER_LINE: usize = 9;

type P2 = [f64; 2];
type P3 = [f64; 3];

/// What is known of a page. Points are in pixels of the photo.
pub struct Seen {
    /// The page's edges from the fold outwards.
    pub top: Vec<Point>,
    pub bottom: Vec<Point>,
    /// Printed lines that run across, and those from top to bottom.
    pub level: Vec<Vec<Point>>,
    pub upright: Vec<Vec<Point>>,
    /// Text runs from top to bottom.
    pub vertical: bool,
}

/// Where the places of a flat page are in the photo, in pixels.
#[derive(Debug)]
pub struct Mesh {
    /// Distance from the fold for each column, from 0 to 1.
    pub at: Vec<f32>,
    /// Rows from the top, each from the fold outwards.
    pub rows: Vec<Vec<Point>>,
    /// How far the paper is turned sideways and up or down, for the same places.
    pub slopes: Vec<Vec<Point>>,
    /// Width / height.
    pub shape: f32,
}

/// Lines of one page, ready for the search.
struct Side {
    points: Vec<P2>,
    /// Where each line begins in `points`: top edge, bottom edge, level, upright.
    begin: Vec<usize>,
    level: usize,
    vertical: bool,
    /// Text lines next to each other with the usual distance.
    pairs: Vec<(usize, usize)>,
}

struct Shape {
    /// Where the top of the fold is in the photo.
    fold: P2,
    turn: [P3; 3],
    focal: f64,
    height: f64,
    widths: [f64; 2],
    /// How far the middle of the fold is off, deep and sideways.
    bow: P2,
    /// For each side: direction in depth and direction downwards.
    ways: [[[[f64; KNOTS]; DOWN]; 2]; 2],
}

impl Shape {
    fn new(p: &[f64; ALL]) -> Self {
        let ((sa, ca), (sb, cb)) = (p[2].sin_cos(), p[3].sin_cos());
        let ways = std::array::from_fn(|side| {
            std::array::from_fn(|kind| {
                std::array::from_fn(|d| std::array::from_fn(|k| p[COMMON + side * SIDE + (kind * DOWN + d) * KNOTS + k]))
            })
        });
        Self {
            fold: [p[0], p[1]],
            // First tilted, then turned like the photo.
            turn: [[cb, -sb * ca, sb * sa], [sb, cb * ca, -cb * sa], [0.0, sa, ca]],
            focal: FOCAL * p[4].exp(),
            height: p[5].exp(),
            widths: [p[6].exp(), p[7].exp()],
            bow: [p[8], p[9]],
            ways,
        }
    }

    fn photo(&self, p: P3) -> P2 {
        let seen: P3 = std::array::from_fn(|i| {
            let from = [self.fold[0] / self.focal, self.fold[1] / self.focal, 1.0][i];
            from + (0..3).map(|k| self.turn[i][k] * p[k]).sum::<f64>()
        });
        [0, 1].map(|i| seen[i] / seen[2].max(0.05) * self.focal)
    }
}

/// How far each column is from the fold, from 0 to 1.
fn spread(i: usize) -> f64 {
    (i as f64 / ACROSS as f64).powf(1.4)
}

/// Smooth values between knots. The same for every sheet, so computed once.
struct Knots([[f64; KNOTS]; ACROSS]);

impl Knots {
    fn new() -> Self {
        let x: [f64; KNOTS] = std::array::from_fn(knot);
        // A natural cubic spline is linear in its values.
        let one = |k: usize| {
            let y: [f64; KNOTS] = std::array::from_fn(|i| f64::from(u8::from(i == k)));
            let mut left = vec![[0.0; KNOTS]; KNOTS];
            let mut right = [0.0; KNOTS];
            (left[0][0], left[KNOTS - 1][KNOTS - 1]) = (1.0, 1.0);
            for i in 1..KNOTS - 1 {
                let (a, b) = (x[i] - x[i - 1], x[i + 1] - x[i]);
                (left[i][i - 1], left[i][i], left[i][i + 1]) = (a / 6.0, (a + b) / 3.0, b / 6.0);
                right[i] = (y[i + 1] - y[i]) / b - (y[i] - y[i - 1]) / a;
            }
            (y, crate::book::solve(left, right).expect("knots are apart"))
        };
        let all: [_; KNOTS] = std::array::from_fn(one);
        Self(std::array::from_fn(|i| {
            let at = (spread(i) + spread(i + 1)) / 2.0;
            let j = x.partition_point(|&k| k <= at).clamp(1, KNOTS - 1);
            let h = x[j] - x[j - 1];
            let (a, b) = ((x[j] - at) / h, (at - x[j - 1]) / h);
            std::array::from_fn(|k| {
                let (y, bend) = &all[k];
                a * y[j - 1] + b * y[j] + ((a.powi(3) - a) * bend[j - 1] + (b.powi(3) - b) * bend[j]) * h * h / 6.0
            })
        }))
    }
}

fn knot(i: usize) -> f64 {
    (i as f64 / (KNOTS - 1) as f64).powf(1.5)
}

/// The points of a sheet in space, in rows from top to bottom.
struct Sheet<'a> {
    shape: &'a Shape,
    side: usize,
    rows: Vec<[P3; ACROSS + 1]>,
}

/// Rows go a little beyond the page.
const BEYOND: f64 = 0.12;

impl<'a> Sheet<'a> {
    fn new(shape: &'a Shape, side: usize, knots: &Knots, rows: usize) -> Self {
        let out = if side == 0 { -1.0 } else { 1.0 };
        let row = |j: usize| {
            let v = -BEYOND + (1.0 + 2.0 * BEYOND) * j as f64 / (rows - 1) as f64;
            let t = 2.0 * v - 1.0;
            let power = [1.0, t, (3.0 * t * t - 1.0) / 2.0];
            let way = |kind: usize| -> [f64; KNOTS] {
                std::array::from_fn(|k| (0..DOWN).map(|d| power[d] * shape.ways[side][kind][d][k]).sum())
            };
            let (deep, down) = (way(0), way(1));
            let bow = 1.0 - t * t;
            let mut p = [bow * shape.bow[1] * shape.height, v * shape.height, bow * shape.bow[0] * shape.height];
            let mut points = [p; ACROSS + 1];
            for i in 0..ACROSS {
                let angle = |way: &[f64; KNOTS]| knots.0[i].iter().zip(way).map(|(a, b)| a * b).sum::<f64>().sin_cos();
                let ((sa, ca), (sb, cb)) = (angle(&deep), angle(&down));
                let step = (spread(i + 1) - spread(i)) * shape.widths[side];
                p = [p[0] + out * ca * cb * step, p[1] + sb * step, p[2] + sa * cb * step];
                points[i + 1] = p;
            }
            points
        };
        Self { shape, side, rows: (0..rows).map(row).collect() }
    }

    /// The two rows around a height, and the share of the second one.
    fn around(&self, y: f64) -> (usize, f64) {
        let at = (y / self.shape.height + BEYOND) / (1.0 + 2.0 * BEYOND) * (self.rows.len() - 1) as f64;
        let j = (at.max(0.0) as usize).min(self.rows.len() - 2);
        (j, at - j as f64)
    }

    fn node(&self, (j, b): (usize, f64), i: usize) -> P3 {
        let (p, q) = (&self.rows[j][i], &self.rows[j + 1][i]);
        std::array::from_fn(|k| p[k] * (1.0 - b) + q[k] * b)
    }

    /// The direction the paper faces along a row, as the parts sideways and down
    /// of a vector that is 1 long.
    fn slopes(&self, v: f64) -> Vec<Point> {
        let (j, b) = self.around(v * self.shape.height);
        let less = |a: P3, b: P3| -> P3 { std::array::from_fn(|k| a[k] - b[k]) };
        let one = |i: usize| {
            let (from, to) = (i.saturating_sub(1), (i + 1).min(ACROSS));
            let across = less(self.node((j, b), to), self.node((j, b), from));
            let down = less(self.rows[j + 1][i], self.rows[j][i]);
            let face = [
                across[1] * down[2] - across[2] * down[1],
                across[2] * down[0] - across[0] * down[2],
                across[0] * down[1] - across[1] * down[0],
            ];
            let long = face.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12) * face[2].signum();
            [(face[0] / long) as f32, (face[1] / long) as f32]
        };
        (0..=ACROSS).map(one).collect()
    }

    /// A place of the flat page in the photo. `s` is from 0 to 1.
    fn picture(&self, s: f64, y: f64) -> P2 {
        let i = (0..ACROSS - 1).find(|&i| spread(i + 1) > s).unwrap_or(ACROSS - 1);
        let t = (s - spread(i)) / (spread(i + 1) - spread(i));
        let row = self.around(y);
        let (p, q) = (self.node(row, i), self.node(row, i + 1));
        self.shape.photo(std::array::from_fn(|k| p[k] + (q[k] - p[k]) * t))
    }

    /// The place on the flat page that a point of the photo shows.
    fn place(&self, point: P2) -> P2 {
        let shape = self.shape;
        let turned = |v: P3| -> P3 { std::array::from_fn(|k| (0..3).map(|i| shape.turn[i][k] * v[i]).sum()) };
        let way = turned([point[0] / shape.focal, point[1] / shape.focal, 1.0]);
        let eye = turned([-shape.fold[0] / shape.focal, -shape.fold[1] / shape.focal, -1.0]);
        let sign = if self.side == 1 { way[2].signum() } else { -way[2].signum() };
        let (mut s, mut y) = (0.0, 0.5 * shape.height);
        for _ in 0..5 {
            let row = self.around(y);
            // On which side of the ray, seen from above.
            let beyond = |p: P3| ((p[0] - eye[0]) * way[2] - (p[2] - eye[2]) * way[0]) * sign;
            let (mut low, mut high) = (0, ACROSS);
            while high - low > 1 {
                let middle = (low + high) / 2;
                if beyond(self.node(row, middle)) < 0.0 { low = middle } else { high = middle }
            }
            let (p, q) = (self.node(row, low), self.node(row, high));
            let (a, b) = (beyond(p), beyond(q));
            let step = spread(high) - spread(low);
            let t = if (b - a).abs() < 1e-9 { 0.0 } else { -a / (b - a) };
            s = (spread(low) + t * step).clamp(-0.05, 1.05);
            let t = (s - spread(low)) / step;
            let (z, here) = (p[2] + t * (q[2] - p[2]), p[1] + t * (q[1] - p[1]));
            y = (y + eye[1] + (z - eye[2]) / way[2] * way[1] - here).clamp(-0.1 * shape.height, 1.1 * shape.height);
        }
        [s, y]
    }
}

struct Search {
    sides: [Side; 2],
    knots: Knots,
    /// 1 unit is a thousandth of the page's height in the photo.
    unit: f64,
    height: f64,
}

/// How much is allowed in each round.
#[derive(Clone, Copy)]
struct Round {
    bend: f64,
    /// Text lines have the same distance.
    even: bool,
    steps: usize,
}

/// Far points count less.
fn soft(off: f64, usual: f64) -> f64 {
    usual * off.signum() * (off / usual).powi(2).ln_1p().sqrt()
}

impl Search {
    /// How far everything is off that belongs to one page.
    fn side(&self, shape: &Shape, side: usize, round: Round, out: &mut Vec<f64>) {
        let seen = &self.sides[side];
        let sheet = Sheet::new(shape, side, &self.knots, ROWS);
        let mut places: Vec<P2> = seen.points.iter().map(|&p| sheet.place(p)).collect();
        let bottom = seen.begin[1];
        let mut middles = Vec::new();
        for (line, ends) in seen.begin.windows(2).enumerate() {
            let places = &mut places[ends[0]..ends[1]];
            let (axis, value) = match line {
                0 => (1, 0.0),
                1 => (1, shape.height),
                _ => {
                    let axis = usize::from(line - 2 < seen.level);
                    let mean = places.iter().map(|p| p[axis]).sum::<f64>() / places.len() as f64;
                    middles.push(mean);
                    (axis, mean)
                }
            };
            places.iter_mut().for_each(|p| p[axis] = value);
            if line < 2 {
                places[0][0] = 0.0;
                places[ends[1] - ends[0] - 1][0] = 1.0;
            }
        }
        for (i, (place, point)) in places.iter().zip(&seen.points).enumerate() {
            let there = sheet.picture(place[0], place[1]);
            // The bottom is often hidden, or shows the pages below.
            let weight = if i < bottom { 0.3 } else if i < seen.begin[2] { 0.18 } else { 1.0 };
            let off = [0, 1].map(|k| (there[k] - point[k]) * self.unit);
            out.extend(off.map(|v| soft(v, 3.0) * weight));
            if i == 0 || i == bottom || i + 1 == bottom || i + 1 == seen.begin[2] {
                out.extend(off.map(|v| v * 0.05));
            }
        }
        if round.even && seen.pairs.len() > 4 {
            let gaps: Vec<f64> = seen.pairs.iter().map(|&(a, b)| middles[b] - middles[a]).collect();
            let usual = f64::from(imaging::median(&mut gaps.iter().map(|&g| g as f32).collect::<Vec<_>>()));
            out.extend(gaps.iter().map(|g| 40.0 * soft(g / usual - 1.0, 0.05)));
        }

        // Paper keeps its lengths and right angles.
        let step = (1.0 + 2.0 * BEYOND) / (ROWS - 1) as f64 * shape.height;
        let weight = 400.0 / ((ROWS / 2 * ACROSS / 2) as f64).sqrt();
        let less = |a: P3, b: P3| -> P3 { std::array::from_fn(|k| a[k] - b[k]) };
        let dot = |a: P3, b: P3| (0..3).map(|k| a[k] * b[k]).sum::<f64>();
        for j in (1..ROWS - 2).step_by(2) {
            for i in (0..ACROSS).step_by(2) {
                let [a, b, c, d] = [(j, i), (j, i + 1), (j + 1, i), (j + 1, i + 1)].map(|(j, i)| sheet.rows[j][i]);
                let down = less(d, b).map(|v| v / step);
                let wide = (spread(i + 1) - spread(i)) * shape.widths[side];
                let across = [0, 1, 2].map(|k| (b[k] - a[k] + d[k] - c[k]) / 2.0 / wide);
                out.push((dot(down, down).sqrt() - 1.0) * weight);
                out.push(dot(down, across) * weight);
            }
        }

        for (kind, ways) in shape.ways[side].iter().enumerate() {
            let cost = round.bend * (kind + 1) as f64;
            for (d, way) in ways.iter().enumerate() {
                let slope = |k: usize| (way[k + 1] - way[k]) / (knot(k + 1) - knot(k));
                out.extend((0..KNOTS - 2).map(|k| (slope(k + 1) - slope(k)) * 0.17 * cost));
                out.extend(way.windows(2).map(|w| (w[1] - w[0]) * 0.3 * cost));
                if d > 0 || kind == 1 {
                    out.extend(way.map(|v| v * if d > 0 { 0.3 * cost } else { round.bend }));
                }
            }
        }
    }

    fn common(&self, p: &[f64; ALL]) -> [f64; 5] {
        // The lens is nearly known, and both pages are equally wide.
        [p[4] * 200.0, (p[6] - p[7]) * 300.0, (p[5] - self.height) * 3.0, p[8] * 100.0, p[9] * 100.0]
    }

    fn off(&self, p: &[f64; ALL], side: usize, round: Round) -> Vec<f64> {
        let mut out = Vec::new();
        self.side(&Shape::new(p), side, round, &mut out);
        out
    }

    fn cost(&self, p: &[f64; ALL], round: Round) -> f64 {
        let sum = |v: &[f64]| v.iter().map(|v| v * v).sum::<f64>();
        (0..2).map(|side| sum(&self.off(p, side, round))).sum::<f64>() + sum(&self.common(p))
    }

    /// Levenberg and Marquardt's way to the least squares.
    fn improve(&self, p: &mut [f64; ALL], round: Round) -> Option<()> {
        const TINY: f64 = 1e-6;
        let mut cost = self.cost(p, round);
        let mut damping = 1e-3;
        let threads = std::thread::available_parallelism().map_or(4, usize::from).clamp(1, 16);
        for _ in 0..round.steps {
            let base = [0, 1].map(|side| self.off(p, side, round));
            // How everything changes with each value.
            let start = &*p;
            let columns: Vec<[Vec<f64>; 2]> = std::thread::scope(|scope| {
                let part = |first: usize| {
                    let base = &base;
                    move || {
                        let one = |i: usize| {
                            [0, 1].map(|side| {
                                let own = COMMON + side * SIDE;
                                if i >= COMMON && !(own..own + SIDE).contains(&i) {
                                    return Vec::new();
                                }
                                let mut moved = *start;
                                moved[i] += TINY;
                                self.off(&moved, side, round).iter().zip(&base[side]).map(|(a, b)| (a - b) / TINY).collect()
                            })
                        };
                        (first..ALL).step_by(threads).map(|i| (i, one(i))).collect::<Vec<_>>()
                    }
                };
                let tasks: Vec<_> = (0..threads).map(|t| scope.spawn(part(t))).collect();
                let mut all: Vec<_> = tasks.into_iter().flat_map(|t| t.join().unwrap()).collect();
                all.sort_by_key(|c| c.0);
                all.into_iter().map(|c| c.1).collect()
            });
            let mut left = vec![[0.0; ALL]; ALL];
            let mut right = [0.0; ALL];
            let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
            for i in 0..ALL {
                for side in 0..2 {
                    right[i] -= dot(&columns[i][side], &base[side]);
                    for j in 0..=i {
                        left[i][j] += dot(&columns[i][side], &columns[j][side]);
                    }
                }
            }
            for (i, j, scale) in [(4, 4, 200.0), (5, 5, 3.0), (8, 8, 100.0), (9, 9, 100.0), (6, 6, 300.0), (7, 7, 300.0)] {
                left[i][j] += scale * scale;
            }
            left[7][6] -= 300.0 * 300.0;
            let [lens, wide, high, deep, beside] = self.common(p);
            for (i, v) in [(4, lens * 200.0), (6, wide * 300.0), (7, -wide * 300.0), (5, high * 3.0), (8, deep * 100.0), (9, beside * 100.0)] {
                right[i] -= v;
            }
            for (i, j) in (0..ALL).flat_map(|i| (0..i).map(move |j| (i, j))) {
                left[j][i] = left[i][j];
            }
            let before = cost;
            for _ in 0..8 {
                let mut damped = left.clone();
                (0..ALL).for_each(|i| damped[i][i] += damping * left[i][i] + 1e-9);
                let way = crate::book::solve(damped, right)?;
                let next: [f64; ALL] = std::array::from_fn(|i| p[i] + way[i]);
                let there = self.cost(&next, round);
                if there < cost {
                    (*p, cost) = (next, there);
                    damping = (damping * 0.2).max(1e-9);
                    break;
                }
                damping *= 6.0;
            }
            if cost > before * 0.9995 {
                break;
            }
        }
        cost.is_finite().then_some(())
    }
}

/// Fewer points for each line, each the middle of some letters.
fn thin(line: &[P2]) -> Vec<P2> {
    let n = line.len().min(PER_LINE);
    let part = |i: usize| &line[i * line.len() / n..(i + 1) * line.len() / n];
    (0..n).map(|i| [0, 1].map(|k| part(i).iter().map(|p| p[k]).sum::<f64>() / part(i).len() as f64)).collect()
}

/// Both pages, the left one first, from a photo of this size. `None` when
/// there is too little print, or no such shape fits.
pub fn find(seen: &[Seen; 2], [w, h]: Point) -> Option<[Mesh; 2]> {
    let long = f64::from(w.max(h));
    let share = |p: &Point| [(f64::from(p[0]) - f64::from(w) / 2.0) / long, (f64::from(p[1]) - f64::from(h) / 2.0) / long];
    if seen.iter().map(|s| s.level.len() + s.upright.len()).sum::<usize>() < 8 {
        return None;
    }
    let sides = seen.each_ref().map(|s| {
        let edges = [&s.top, &s.bottom].map(|e| e.iter().map(share).collect::<Vec<P2>>());
        let lines = s.level.iter().chain(&s.upright).map(|l| thin(&l.iter().map(share).collect::<Vec<_>>()));
        let mut side = Side { points: Vec::new(), begin: vec![0], level: s.level.len(), vertical: s.vertical, pairs: Vec::new() };
        for line in edges.into_iter().chain(lines) {
            side.points.extend(line);
            side.begin.push(side.points.len());
        }
        side
    });
    let ends = |s: &Side| (s.points[0], s.points[s.begin[1]]);
    let ((a, b), (c, d)) = (ends(&sides[0]), ends(&sides[1]));
    let middle = |a: P2, b: P2| [0, 1].map(|k| (a[k] + b[k]) / 2.0);
    let (top, bottom) = (middle(a, c), middle(b, d));
    let tall = (bottom[0] - top[0]).hypot(bottom[1] - top[1]);
    if tall < 0.05 {
        return None;
    }
    let mut p = [0.0; ALL];
    (p[0], p[1]) = (top[0], top[1]);
    p[3] = (top[0] - bottom[0]).atan2(bottom[1] - top[1]);
    p[5] = (tall / FOCAL).ln();
    (p[6], p[7]) = (p[5] + 0.68f64.ln(), p[5] + 0.68f64.ln());
    for side in 0..2 {
        for k in 0..KNOTS {
            // Out of the fold towards the camera, then level.
            p[COMMON + side * SIDE + k] = -0.75 * (1.0 - k as f64 / (KNOTS - 1) as f64);
        }
    }
    let mut search = Search { sides, knots: Knots::new(), unit: 1000.0 / tall, height: p[5] };
    search.improve(&mut p, Round { bend: 20.0, even: false, steps: 15 })?;
    search.improve(&mut p, Round { bend: 4.0, even: false, steps: 20 })?;
    let shape = Shape::new(&p);
    for side in 0..2 {
        search.sides[side].pairs = pairs(&search.sides[side], &Sheet::new(&shape, side, &search.knots, ROWS));
    }
    search.improve(&mut p, Round { bend: 4.0, even: true, steps: 30 })?;

    let shape = Shape::new(&p);
    let back = |[x, y]: P2| [(x * long + f64::from(w) / 2.0) as f32, (y * long + f64::from(h) / 2.0) as f32];
    let mesh = |side: usize| {
        let sheet = Sheet::new(&shape, side, &search.knots, 60);
        let row = |j: usize| (0..=ACROSS).map(|i| back(sheet.picture(spread(i), shape.height * j as f64 / FINE as f64))).collect();
        let mesh = Mesh { at: (0..=ACROSS).map(|i| spread(i) as f32).collect(), rows: (0..=FINE).map(row).collect(), slopes: (0..=FINE).map(|j| sheet.slopes(j as f64 / FINE as f64)).collect(), shape: (shape.widths[side] / shape.height) as f32 };
        (mesh.sane() && sheet.fits(&search.sides[side], search.unit)).then_some(mesh)
    };
    Some([mesh(0)?, mesh(1)?])
}

/// Rows of the finished mesh.
const FINE: usize = 32;

impl Mesh {
    /// Every part of the page is seen from the front.
    fn sane(&self) -> bool {
        let area = |a: Point, b: Point, c: Point| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let mut signs = [0.0f32; 2];
        for rows in self.rows.windows(2) {
            for i in 0..rows[0].len() - 1 {
                signs[usize::from(area(rows[0][i], rows[0][i + 1], rows[1][i]) > 0.0)] += self.at[i + 1] - self.at[i];
            }
        }
        let finite = self.rows.iter().flatten().flatten().all(|v| v.is_finite());
        // Right beside the fold a page may hide a little of itself.
        finite && signs[0].min(signs[1]) < 0.06 * (signs[0] + signs[1]) && (0.35..1.8).contains(&self.shape)
    }
}

impl Sheet<'_> {
    /// Most print is where the sheet says, and the corners aren't elsewhere.
    fn fits(&self, seen: &Side, unit: f64) -> bool {
        let mut off = Vec::new();
        for (line, ends) in seen.begin.windows(2).enumerate().skip(2) {
            let axis = usize::from(line - 2 < seen.level);
            let points = &seen.points[ends[0]..ends[1]];
            let places: Vec<P2> = points.iter().map(|&p| self.place(p)).collect();
            let mean = places.iter().map(|p| p[axis]).sum::<f64>() / places.len() as f64;
            for (place, point) in places.iter().zip(points) {
                let there = if axis == 1 { self.picture(place[0], mean) } else { self.picture(mean, place[1]) };
                off.push(((there[0] - point[0]).hypot(there[1] - point[1]) * unit) as f32);
            }
        }
        let top = self.picture(1.0, 0.0);
        let corner = seen.points[seen.begin[1] - 1];
        let near = far([top[0] as f32, top[1] as f32], [corner[0] as f32, corner[1] as f32]) * (unit as f32) < 60.0;
        near && (off.is_empty() || imaging::median(&mut off) < 3.0)
    }
}

/// Lines of text next to each other that have the usual distance.
fn pairs(seen: &Side, sheet: &Sheet) -> Vec<(usize, usize)> {
    let axis = usize::from(!seen.vertical);
    let (from, to) = if seen.vertical { (seen.level, seen.begin.len() - 3) } else { (0, seen.level) };
    if to < from + 8 {
        return Vec::new();
    }
    let middle = |line: usize| {
        let points = &seen.points[seen.begin[line + 2]..seen.begin[line + 3]];
        points.iter().map(|&p| sheet.place(p)[axis]).sum::<f64>() / points.len() as f64
    };
    let mut lines: Vec<(usize, f64)> = (from..to).map(|l| (l, middle(l))).collect();
    lines.sort_by(|a, b| a.1.total_cmp(&b.1));
    let gaps: Vec<f64> = lines.windows(2).map(|p| p[1].1 - p[0].1).collect();
    let usual = f64::from(imaging::median(&mut gaps.iter().map(|&g| g as f32).collect::<Vec<_>>()));
    lines.windows(2).zip(gaps).filter(|(_, g)| (g - usual).abs() < 0.15 * usual).map(|(p, _)| (p[0].0, p[1].0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHOTO: Point = [3000.0, 4000.0];

    /// A book held at an angle, whose pages bend more at the bottom.
    fn book(turn: f64) -> [f64; ALL] {
        let mut p = [0.0; ALL];
        (p[1], p[2], p[3], p[5]) = (-0.2, -0.15, turn, -0.6);
        (p[6], p[7]) = (p[5] - 0.35, p[5] - 0.35);
        for side in 0..2 {
            for k in 0..KNOTS {
                let out = 1.0 - k as f64 / (KNOTS - 1) as f64;
                p[COMMON + side * SIDE + k] = -(1.1 - 0.3 * side as f64) * out * out;
            }
        }
        p
    }

    fn pixel(p: P2) -> Point {
        [(p[0] * 4000.0 + 1500.0) as f32, (p[1] * 4000.0 + 2000.0) as f32]
    }

    #[test]
    fn a_book_is_found_in_space_from_its_print() {
        for (vertical, turn) in [(false, 0.05), (true, -0.1), (false, 1.5)] {
            let shape = Shape::new(&book(turn));
            let knots = Knots::new();
            let sheets = [0, 1].map(|side| Sheet::new(&shape, side, &knots, 60));
            let at = |side: usize, s: f64, v: f64| pixel(sheets[side].picture(s, v * shape.height));
            let steps = |n: usize| (0..=n).map(move |i| i as f64 / n as f64);
            let seen = [0, 1].map(|side: usize| {
                let across = |v: f64| steps(40).map(|s| at(side, 0.12 + 0.76 * s, v)).collect::<Vec<_>>();
                let down = |s: f64| steps(40).map(|v| at(side, s, 0.1 + 0.8 * v)).collect::<Vec<_>>();
                let many = 24;
                let place = |i: usize, from: f64| from + (1.0 - 2.0 * from) * i as f64 / (many - 1) as f64;
                let (level, upright) = if vertical {
                    (vec![across(0.1)], (0..many).map(|i| down(place(i, 0.12))).collect())
                } else {
                    ((0..many).map(|i| across(place(i, 0.1))).collect(), vec![down(0.12), down(0.88)])
                };
                // Nobody sees the edges exactly.
                let rough = |v: f64| steps(40).map(|s| at(side, s, v + 0.002 * (s * 40.0).sin())).collect();
                Seen { top: rough(0.0), bottom: rough(1.0), level, upright, vertical }
            });
            let meshes = find(&seen, PHOTO).expect("there is enough print");
            let tall = far(at(0, 1.0, 0.0), at(0, 1.0, 1.0));
            for (side, mesh) in meshes.iter().enumerate() {
                assert!((mesh.shape - (-0.35f32).exp()).abs() < 0.03, "{} wide", mesh.shape);
                for (row, v) in mesh.rows.iter().zip(steps(FINE)) {
                    for (&found, &s) in row.iter().zip(&mesh.at).filter(|(_, s)| (0.1..0.9).contains(*s)) {
                        let off = far(found, at(side, s.into(), v)) / tall;
                        assert!(off < 0.012, "vertical {vertical} turn {turn} side {side} at {s} {v}: {off}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_page_without_print_has_no_known_shape() {
        let edge = |y: f32| vec![[1500.0, y], [2500.0, y]];
        let blank = || Seen { top: edge(500.0), bottom: edge(2000.0), level: Vec::new(), upright: Vec::new(), vertical: false };
        assert!(find(&[blank(), blank()], PHOTO).is_none());
    }
}
