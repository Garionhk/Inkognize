//! Make a page flat with what is printed on it.
//!
//! Lines of text, rules, margins and columns are straight and square on paper.
//! They are traced in a page that is almost flat, and a smooth shift is found
//! that makes them so in the picture too. Handwriting is not that even, so it
//! never bends a page.

use image::RgbImage;
use serde::{Deserialize, Serialize};

use crate::{
    book::{far, solve},
    imaging::{self, Point},
};

/// Height of the picture in which lines are traced.
pub const TRACED: f32 = 1000.0;
/// Room around the page while it changes its shape.
const ROOM: f32 = 0.07;

/// Where each place of the flat page comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shift {
    /// Rows of places in the page before, both from 0 to 1 when inside it.
    from: Vec<Vec<Point>>,
    /// Width and height, compared to the page before.
    pub size: Point,
}

impl Shift {
    fn none() -> Self {
        let at = |i: usize, n: usize| -ROOM + (1.0 + 2.0 * ROOM) * i as f32 / (n - 1) as f32;
        let from = (0..DOWN).map(|j| (0..ACROSS).map(|i| [at(i, ACROSS), at(j, DOWN)]).collect()).collect();
        Self { from, size: [1.0 + 2.0 * ROOM; 2] }
    }

    /// Pages are nearly flat before, so nothing moves far or folds over.
    fn sane(&self) -> bool {
        let near = self.from.iter().zip(Self::none().from).all(|(a, b)| a.iter().zip(b).all(|(a, b)| far(*a, b) < 0.14));
        let right = self.from.iter().all(|row| row.windows(2).all(|p| p[1][0] > p[0][0]));
        near && right && self.from.windows(2).all(|r| r[0].iter().zip(&r[1]).all(|(a, b)| b[1] > a[1]))
    }

    pub fn at(&self, [x, y]: Point) -> Point {
        let (across, down) = (self.from[0].len(), self.from.len());
        let (gx, gy) = (x * (across - 1) as f32, y * (down - 1) as f32);
        let (i, j) = ((gx.max(0.0) as usize).min(across - 2), (gy.max(0.0) as usize).min(down - 2));
        let (a, b) = (gx - i as f32, gy - j as f32);
        std::array::from_fn(|k| {
            let row = |j: usize| self.from[j][i][k] * (1.0 - a) + self.from[j][i + 1][k] * a;
            row(j) * (1.0 - b) + row(j + 1) * b
        })
    }

    /// The same without the room around the page.
    fn trimmed(&self) -> Self {
        const N: usize = 200;
        let share = |i: usize| i as f32 / N as f32;
        let (mut low, mut high) = ([1.0f32; 2], [0.0f32; 2]);
        for (i, j) in (0..=N).flat_map(|i| (0..=N).map(move |j| (i, j))) {
            let p = [share(i), share(j)];
            if self.at(p).iter().all(|v| (0.0..=1.0).contains(v)) {
                low = [0, 1].map(|k| low[k].min(p[k]));
                high = [0, 1].map(|k| high[k].max(p[k]));
            }
        }
        let place = |v: usize, n: usize, k: usize| low[k] + (high[k] - low[k]) * v as f32 / (n - 1) as f32;
        let round = |v: f32| (v * 20_000.0).round() / 20_000.0;
        let from = (0..DOWN)
            .map(|j| (0..ACROSS).map(|i| self.at([place(i, ACROSS, 0), place(j, DOWN, 1)]).map(round)).collect())
            .collect();
        Self { from, size: [0, 1].map(|k| self.size[k] * (high[k] - low[k])) }
    }
}

/// Sample a page that may be asked for places outside of it. There it goes on
/// as blank paper, instead of showing the table or the other page.
pub fn color(p: Point, page: impl Fn(Point) -> image::Rgb<u8>) -> image::Rgb<u8> {
    if p.iter().all(|v| (0.0..=1.0).contains(v)) {
        return page(p);
    }
    let inside = |by: f32| page(p.map(|v| v.clamp(by, 1.0 - by)));
    [0.012, 0.025, 0.04, 0.055].map(inside).into_iter().max_by_key(|c| c.0.into_iter().min()).unwrap()
}

/// Straighten what is printed on a page. `None` when there isn't enough.
pub fn find(page: &RgbImage) -> Option<Shift> {
    let mut shift = Shift::none();
    let mut best: Option<([Option<f32>; 2], Shift)> = None;
    for pass in 0..4 {
        let (picture, inside) = shifted(page, &shift);
        let Some(lines) = Lines::trace(&picture, &inside, 4) else { break };
        let off = lines.off(picture.height() as f32);
        // Bending has to help each time.
        if best.as_ref().is_some_and(|b| worse(off, b.0)) || !shift.sane() {
            break;
        }
        best = Some((off, shift.clone()));
        if pass < 3 {
            shift = lines.straighten(&shift, picture.width() as f32, picture.height() as f32)?;
        }
    }
    let (_, shift) = best.filter(|b| b.1 != Shift::none())?;
    Some(shift.trimmed())
}

/// Printed lines of a page as places from 0 to 1.
pub struct Printed {
    pub level: Vec<Vec<Point>>,
    pub upright: Vec<Vec<Point>>,
    /// Text runs from top to bottom.
    pub vertical: bool,
    off: [Option<f32>; 2],
}

impl Printed {
    /// Whether lines are straighter, or as straight, than on another picture.
    pub fn as_good_as(&self, other: &Self) -> bool {
        !worse(self.off, other.off)
    }
}

pub fn printed(page: &RgbImage, shift: Option<&Shift>) -> Option<Printed> {
    let none = Shift::none();
    let shift = shift.unwrap_or(&none);
    let (picture, inside) = shifted(page, shift);
    let (w, h) = (picture.width() as f32, picture.height() as f32);
    let lines = Lines::trace(&picture, &inside, 1)?;
    let places = |lines: &[Traced]| {
        lines.iter().filter(|l| l.len() >= 3).map(|l| l.iter().map(|p| shift.at([p[0] / w, p[1] / h])).collect()).collect()
    };
    Some(Printed { level: places(&lines.level), upright: places(&lines.upright), vertical: lines.vertical, off: lines.off(h) })
}

/// Compare how far lines are off, for the directions that were seen both times.
fn worse(now: [Option<f32>; 2], before: [Option<f32>; 2]) -> bool {
    now.iter().zip(before).filter_map(|(a, b)| Some((*a)? - b?)).sum::<f32>() > 0.0
}

fn shifted(page: &RgbImage, shift: &Shift) -> (RgbImage, Vec<bool>) {
    let (w, h) = (page.width() as f32, page.height() as f32);
    let (out_w, out_h) = ((w * shift.size[0]) as u32, (h * shift.size[1]) as u32);
    let mut inside = vec![false; (out_w * out_h) as usize];
    let picture = RgbImage::from_fn(out_w, out_h, |x, y| {
        let p = shift.at([(x as f32 + 0.5) / out_w as f32, (y as f32 + 0.5) / out_h as f32]);
        // The edges of the paper are dark, but not printed.
        inside[(y * out_w + x) as usize] = p.iter().all(|v| (0.025..=0.975).contains(v));
        color(p, |[u, v]| imaging::sample(page, u * w - 0.5, v * h - 0.5))
    });
    (picture, inside)
}

// ---- tracing ----

/// Points that belong to one straight line.
type Traced = Vec<Point>;

struct Lines {
    level: Vec<Traced>,
    upright: Vec<Traced>,
    /// Text runs from top to bottom.
    vertical: bool,
}

struct Text {
    points: Traced,
    /// Where it begins and ends.
    ends: [f32; 2],
}

fn flip(points: &[Point]) -> Traced {
    points.iter().map(|&[x, y]| [y, x]).collect()
}

impl Lines {
    /// `None` with fewer than `least` lines of text.
    fn trace(picture: &RgbImage, inside: &[bool], least: usize) -> Option<Self> {
        let (w, h) = (picture.width() as usize, picture.height() as usize);
        let ink = ink(picture, inside);
        let across = trace(&ink, w, h);
        let turned: Vec<u8> = (0..w * h).map(|i| ink[(i % h) * w + i / h]).collect();
        let down = trace(&turned, h, w);
        let share = |text: &[Text], long: usize| text.iter().map(|t| t.ends[1] - t.ends[0]).sum::<f32>() / long as f32;
        let vertical = share(&down.0, h) > share(&across.0, w);
        let ((text, rules), long, size) = if vertical { (down, h, w) } else { (across, w, h) };
        if text.len() < least {
            return None;
        }
        let margins: Vec<Traced> = [0, 1].iter().filter_map(|&end| margin(&text, end, long as f32, size as f32)).collect();
        let along: Vec<Traced> = text.into_iter().map(|t| t.points).chain(rules).collect();
        let flipped = |lines: &[Traced]| lines.iter().map(|l| flip(l)).collect();
        // Both hold points as x and y of the picture.
        Some(if vertical {
            Self { level: margins, upright: flipped(&along), vertical }
        } else {
            Self { level: along, upright: flipped(&margins), vertical }
        })
    }

    /// How far lines are from level and upright, in shares of the height.
    fn off(&self, h: f32) -> [Option<f32>; 2] {
        let one = |lines: &[Traced], axis: usize| {
            let mut all: Vec<f32> = lines
                .iter()
                .filter_map(|line| {
                    let curve = Curve::fit(line, 1 - axis)?;
                    let [from, to] = extent(line, 1 - axis);
                    let y = (0..=10).map(|i| curve.at(from + (to - from) * i as f32 / 10.0));
                    let (low, high) = y.fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
                    Some((high - low) / h)
                })
                .collect();
            (!all.is_empty()).then(|| imaging::median(&mut all))
        };
        [one(&self.level, 1), one(&self.upright, 0)]
    }

    fn straighten(&self, before: &Shift, w: f32, h: f32) -> Option<Shift> {
        let up = field(&self.level, [w, h], 1, !self.vertical)?;
        let side = field(&self.upright, [w, h], 0, self.vertical)?;
        let at = |f: &[f64], x: f32, y: f32| {
            weights([x, y], [w, h]).iter().map(|&(i, v)| f[i] * f64::from(v)).sum::<f64>() as f32
        };
        let mut shift = before.clone();
        for (j, row) in shift.from.iter_mut().enumerate() {
            for (i, from) in row.iter_mut().enumerate() {
                let (x, y) = (i as f32 / (ACROSS - 1) as f32 * w, j as f32 / (DOWN - 1) as f32 * h);
                // The place that moves here.
                let (mut a, mut b) = (x, y);
                for _ in 0..8 {
                    (a, b) = (x - at(&side, a, b), y - at(&up, a, b));
                }
                *from = before.at([a / w, b / h]);
            }
        }
        Some(shift)
    }
}

fn extent(line: &[Point], axis: usize) -> [f32; 2] {
    line.iter().fold([f32::MAX, f32::MIN], |[a, b], p| [a.min(p[axis]), b.max(p[axis])])
}

/// What is printed, without shadows, fingers and the edges of the paper.
fn ink(picture: &RgbImage, inside: &[bool]) -> Vec<u8> {
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let small = imaging::fit(picture, (w.max(h) / 2) as u32);
    let (sw, sh) = (small.width() as usize, small.height() as usize);
    let least = |p: &image::Rgb<u8>| p.0.into_iter().min().unwrap();
    let gray: Vec<u8> = small.pixels().map(least).collect();
    let paper = imaging::spread_value(&imaging::spread_value(&gray, sw, sh, 8, true), sw, sh, 8, false);
    let paper = imaging::box_blur(&paper, sw, sh, 6);
    // Skin is redder than paper.
    let mut red: Vec<f32> = small.pixels().map(|p| f32::from(p.0[0]) - f32::from(p.0[2])).collect();
    let usual = imaging::median(&mut red.clone());
    let skin: Vec<u8> = red.iter_mut().map(|v| u8::from(*v > usual + 38.0)).collect();
    let skin = imaging::spread_value(&imaging::spread_value(&skin, sw, sh, 2, false), sw, sh, 12, true);
    picture
        .pixels()
        .enumerate()
        .map(|(i, p)| {
            let near = ((i / w) * sh / h).min(sh - 1) * sw + ((i % w) * sw / w).min(sw - 1);
            let dark = f32::from(least(p)) < 0.84 * f32::from(paper[near]).max(40.0);
            u8::from(dark && inside[i] && skin[near] == 0)
        })
        .collect()
}

/// Lines of text and rules that run from left to right.
fn trace(ink: &[u8], w: usize, h: usize) -> (Vec<Text>, Vec<Traced>) {
    let joined = imaging::spread_value(&imaging::spread_value(ink, w, h, 1, true), w, h, 1, false);
    let (mut letters, mut rules) = (Vec::new(), Vec::new());
    for part in imaging::components(&joined, w, h) {
        let [x0, y0, x1, y1] = part.bounds;
        let (wide, tall) = (x1 - x0 + 1, y1 - y0 + 1);
        if wide * 4 > w && tall * 33 < h {
            let mut columns = vec![(0.0f32, 0.0f32); wide / 8 + 1];
            for i in part.pixels {
                let column = &mut columns[(i % w - x0) / 8];
                *column = (column.0 + (i / w) as f32, column.1 + 1.0);
            }
            let middle = |(i, c): (usize, &(f32, f32))| (c.1 > 0.0).then(|| [(x0 + i * 8 + 4) as f32, c.0 / c.1]);
            rules.push(columns.iter().enumerate().filter_map(middle).collect());
        } else if (5..50).contains(&tall) && wide < 90 && part.pixels.len() > 12 {
            letters.push([x0, y0, x1 + 1, y1 + 1].map(|v| v as f32));
        }
    }
    if letters.len() < 20 {
        return (Vec::new(), rules);
    }
    letters.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let em = imaging::median(&mut letters.iter().map(|l| l[3] - l[1]).collect::<Vec<_>>());
    // Each letter goes on with the nearest one to the right.
    let middle = |l: &[f32; 4]| (l[1] + l[3]) / 2.0;
    let mut next = vec![None; letters.len()];
    let mut first = vec![true; letters.len()];
    for (i, l) in letters.iter().enumerate() {
        let near = (i + 1..letters.len())
            .take_while(|&j| letters[j][0] - l[2] < 2.2 * em)
            .filter(|&j| letters[j][0] > l[0] && letters[j][0] - l[2] > -0.4 * em && (middle(&letters[j]) - middle(l)).abs() < 0.55 * em)
            .min_by(|&a, &b| {
                let off = |j: usize| (letters[j][0] - l[2]).max(0.0) + 2.0 * (middle(&letters[j]) - middle(l)).abs();
                off(a).total_cmp(&off(b))
            });
        if let Some(j) = near.filter(|&j| first[j]) {
            next[i] = Some(j);
            first[j] = false;
        }
    }
    let chains: Vec<Vec<[f32; 4]>> = (0..letters.len())
        .filter(|&i| first[i])
        .map(|i| std::iter::successors(Some(i), |&i| next[i]).map(|i| letters[i]).collect::<Vec<_>>())
        .filter(|c| c.len() >= 5 && c[c.len() - 1][2] - c[0][0] > 0.12 * w as f32)
        .collect();
    if chains.is_empty() {
        return (Vec::new(), rules);
    }
    // Latin letters stand on a line, Chinese ones are centered.
    let lines = |height: &dyn Fn(&[f32; 4]) -> f32| -> (f32, Vec<Text>) {
        let mut rough = Vec::new();
        let lines = chains
            .iter()
            .filter_map(|chain| {
                let points: Traced = chain.iter().map(|l| [(l[0] + l[2]) / 2.0, height(l)]).collect();
                let curve = Curve::fit(&points, 0)?;
                let off = |p: &Point| (p[1] - curve.at(p[0])).abs();
                let usual = imaging::median(&mut points.iter().map(off).collect::<Vec<_>>());
                rough.push(usual);
                let points = points.iter().filter(|p| off(p) < 3.0 * usual + 1.5).copied().collect();
                Some(Text { points, ends: [chain[0][0], chain[chain.len() - 1][2]] })
            })
            .collect();
        (if rough.is_empty() { f32::MAX } else { imaging::median(&mut rough) }, lines)
    };
    let (standing, centered) = (lines(&|l| l[3]), lines(&middle));
    let (rough, text) = if standing.0 < 0.9 * centered.0 { standing } else { centered };
    // Handwriting jumps up and down.
    if rough > ROUGH * em { (Vec::new(), rules) } else { (text, rules) }
}

/// How uneven printed lines are at most, compared to the height of letters.
const ROUGH: f32 = 0.12;

/// A line through the beginnings or ends of many lines of text, as points
/// across and along the text. Indented and short lines are left out.
fn margin(text: &[Text], end: usize, long: f32, size: f32) -> Option<Traced> {
    let places: Traced = text
        .iter()
        .filter(|t| t.ends[1] - t.ends[0] > 0.3 * long)
        .map(|t| [t.ends[end], t.points.iter().map(|p| p[1]).sum::<f32>() / t.points.len() as f32])
        .collect();
    let mut best: (usize, Traced) = (0, Vec::new());
    for a in &places {
        for b in places.iter().filter(|b| b[1] - a[1] > 0.2 * size) {
            let lean = (b[0] - a[0]) / (b[1] - a[1]);
            let off = |p: &&Point| (p[0] - a[0] - lean * (p[1] - a[1])).abs();
            let on = places.iter().filter(|p| off(p) < 0.006 * long).count();
            if lean.abs() < 0.12 && on > best.0 {
                best = (on, places.iter().filter(|p| off(p) < 0.008 * long).copied().collect());
            }
        }
    }
    let [from, to] = extent(&best.1, 1);
    // Points of the text's own direction first, like the text itself.
    (places.len() >= 8 && best.0 >= 6 && best.0 * 20 >= places.len() * 7 && to - from > 0.35 * size).then(|| flip(&best.1))
}

/// A parabola through points: the other coordinate from the one on `axis`.
struct Curve {
    middle: f32,
    scale: f32,
    terms: [f64; 3],
}

impl Curve {
    fn fit(points: &[Point], axis: usize) -> Option<Self> {
        if points.len() < 3 {
            return None;
        }
        let [from, to] = extent(points, axis);
        let mut curve = Self { middle: (from + to) / 2.0, scale: ((to - from) / 2.0).max(1.0), terms: [0.0; 3] };
        let mut left = vec![[0.0; 3]; 3];
        let mut right = [0.0; 3];
        for p in points {
            let t = curve.powers(p[axis]);
            for a in 0..3 {
                right[a] += t[a] * f64::from(p[1 - axis]);
                (0..3).for_each(|b| left[a][b] += t[a] * t[b]);
            }
        }
        // Few points give a straight line.
        left[2][2] += if points.len() > 12 { 1e-3 } else { 1e6 };
        left[1][1] += 1e-6;
        curve.terms = solve(left, right)?;
        Some(curve)
    }

    fn powers(&self, x: f32) -> [f64; 3] {
        let t = f64::from((x - self.middle) / self.scale);
        [1.0, t, t * t]
    }

    fn at(&self, x: f32) -> f32 {
        self.powers(x).iter().zip(self.terms).map(|(a, b)| a * b).sum::<f64>() as f32
    }
}

// ---- bending ----

const ACROSS: usize = 25;
const DOWN: usize = 33;
/// Knots of the shift that is searched.
const NX: usize = 17;
const NY: usize = 13;
const NODES: usize = NX * NY;

/// The four knots around a place, and how much each counts.
type Knots = [(usize, f32); 4];

fn weights([x, y]: Point, [w, h]: Point) -> Knots {
    let gx = (x / w).clamp(0.0, 1.0) * (NX - 1) as f32;
    let gy = (y / h).clamp(0.0, 1.0) * (NY - 1) as f32;
    let (i, j) = ((gx as usize).min(NX - 2), (gy as usize).min(NY - 2));
    let (a, b) = (gx - i as f32, gy - j as f32);
    let at = j * NX + i;
    [(at, (1.0 - a) * (1.0 - b)), (at + 1, a * (1.0 - b)), (at + NX, (1.0 - a) * b), (at + NX + 1, a * b)]
}

/// How far each knot moves along `axis`, so that all points of a line get the
/// same place there. `even` also gives lines next to each other the same distance.
fn field(lines: &[Traced], size: Point, axis: usize, even: bool) -> Option<Vec<f64>> {
    let lines: Vec<&Traced> = lines.iter().filter(|l| l.len() >= 3).collect();
    if lines.is_empty() {
        return Some(vec![0.0; NODES]);
    }
    let stiff = stiffness(if even { 6.0 } else { 12.0 });
    let points: Vec<Vec<(Knots, f64)>> =
        lines.iter().map(|l| l.iter().map(|p| (weights(*p, size), f64::from(p[axis]))).collect()).collect();
    let mut trust: Vec<Vec<f64>> = points.iter().map(|l| vec![1.0; l.len()]).collect();
    let mut found = [0.0f64; NODES];
    for round in 0..10 {
        let mut left = stiff.clone();
        let mut right = [0.0f64; NODES];
        // Mean place, mean weights and trust of each line.
        let mut means = Vec::new();
        for (line, trust) in points.iter().zip(&trust) {
            let sum: f64 = trust.iter().sum();
            let place = line.iter().zip(trust).map(|(p, t)| p.1 * t).sum::<f64>() / sum;
            let mut mean = [0.0f64; NODES];
            for ((knots, at), t) in line.iter().zip(trust) {
                for &(i, a) in knots {
                    mean[i] += f64::from(a) * t / sum;
                    right[i] -= t * f64::from(a) * (at - place);
                    knots.iter().for_each(|&(j, b)| left[i][j] += t * f64::from(a) * f64::from(b));
                }
            }
            outer(&mut left, &mean, -sum);
            means.push((place, mean, sum));
        }
        if even && round > 2 {
            let places: Vec<f64> = means.iter().map(|m| m.0 + m.1.iter().zip(&found).map(|(a, b)| a * b).sum::<f64>()).collect();
            for (a, b, apart) in neighbors(&lines, &places, axis) {
                let between: [f64; NODES] = std::array::from_fn(|i| means[b].1[i] - means[a].1[i]);
                let weight = 0.3 * means[a].2.min(means[b].2);
                let missing = apart - (means[b].0 - means[a].0);
                outer(&mut left, &between, weight);
                right.iter_mut().zip(&between).for_each(|(r, v)| *r += weight * v * missing);
            }
        }
        found = solve(left, right)?;
        let moved = |(knots, at): &(Knots, f64)| at + knots.iter().map(|&(i, a)| f64::from(a) * found[i]).sum::<f64>();
        let off: Vec<Vec<f64>> = points
            .iter()
            .zip(&means)
            .map(|(line, (place, mean, _))| {
                let middle = place + mean.iter().zip(&found).map(|(a, b)| a * b).sum::<f64>();
                line.iter().map(|p| (moved(p) - middle).abs()).collect()
            })
            .collect();
        let usual = imaging::median(&mut off.iter().flatten().map(|v| *v as f32).collect::<Vec<_>>());
        let limit = f64::from(2.5 * usual).max(1.0);
        trust = off.iter().map(|l| l.iter().map(|v| 1.0 / (1.0 + (v / limit).powi(2))).collect()).collect();
    }
    Some(found.to_vec())
}

/// Add `scale` times a vector times itself.
fn outer(matrix: &mut [[f64; NODES]], v: &[f64; NODES], scale: f64) {
    let used: Vec<usize> = (0..NODES).filter(|&i| v[i] != 0.0).collect();
    for &i in &used {
        used.iter().for_each(|&j| matrix[i][j] += scale * v[i] * v[j]);
    }
}

/// Lines next to each other, with the distance they should have: that of most
/// lines, or 0 for two parts of one line.
fn neighbors(lines: &[&Traced], places: &[f64], axis: usize) -> Vec<(usize, usize, f64)> {
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|&a, &b| places[a].total_cmp(&places[b]));
    let gaps: Vec<(usize, usize, f64)> = order.windows(2).map(|p| (p[0], p[1], places[p[1]] - places[p[0]])).collect();
    let mut wide: Vec<f32> = gaps.iter().map(|g| g.2 as f32).filter(|g| *g > 12.0).collect();
    if wide.len() < 6 {
        return Vec::new();
    }
    let usual = f64::from(imaging::median(&mut wide));
    let apart = |a: usize, b: usize| {
        let ([a0, a1], [b0, b1]) = (extent(lines[a], 1 - axis), extent(lines[b], 1 - axis));
        a0 > b1 || b0 > a1
    };
    gaps.into_iter()
        .filter_map(|(a, b, gap)| {
            if (gap - usual).abs() < 0.15 * usual {
                Some((a, b, usual))
            } else {
                (gap < 0.15 * usual && apart(a, b)).then_some((a, b, 0.0))
            }
        })
        .collect()
}

/// The cost of bends, so that the shift is smooth where nothing is printed.
fn stiffness(bend: f64) -> Vec<[f64; NODES]> {
    let mut out = vec![[0.0; NODES]; NODES];
    let mut add = |terms: &[(usize, f64)], scale: f64| {
        for &(i, a) in terms {
            terms.iter().for_each(|&(j, b)| out[i][j] += a * b * scale * scale);
        }
    };
    for (i, j) in (0..NX).flat_map(|i| (0..NY).map(move |j| (i, j))) {
        let at = j * NX + i;
        if (1..NX - 1).contains(&i) {
            add(&[(at - 1, 1.0), (at, -2.0), (at + 1, 1.0)], bend);
        }
        if (1..NY - 1).contains(&j) {
            add(&[(at - NX, 1.0), (at, -2.0), (at + NX, 1.0)], bend);
        }
        if i < NX - 1 && j < NY - 1 {
            add(&[(at, 1.0), (at + 1, -1.0), (at + NX, -1.0), (at + NX + 1, 1.0)], 6.0);
        }
        add(&[(at, 1.0)], 0.03);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 700.0;

    /// Lines of small blocks, moved by `bend` and up to `jump` up or down.
    fn page(bend: impl Fn(Point) -> Point, jump: f32) -> RgbImage {
        let letter = |x: f32, y: f32| {
            let (line, column) = ((y - 80.0).div_euclid(24.0), (x - 90.0).div_euclid(13.0));
            let wild = ((line * 12.9898 + column * 78.233).sin() * 43758.547).fract() * jump;
            let (dy, dx) = ((y - 80.0).rem_euclid(24.0) - 7.0 - wild, (x - 90.0).rem_euclid(13.0));
            (0.0..35.0).contains(&line) && (0.0..40.0).contains(&column) && (0.0..11.0).contains(&dy) && dx < 8.0
        };
        RgbImage::from_fn(W as u32, TRACED as u32, |x, y| {
            let [u, v] = bend([x as f32, y as f32]);
            image::Rgb(if letter(u, v) { [40, 40, 45] } else { [238, 234, 226] })
        })
    }

    fn off(page: &RgbImage) -> [Option<f32>; 2] {
        Lines::trace(page, &vec![true; page.pixels().len()], 4).unwrap().off(TRACED)
    }

    #[test]
    fn print_makes_a_page_flat() {
        let bent = |[x, y]: Point| {
            let t = x / W;
            [x + 0.05 * (y - 500.0), y + 60.0 * t * t * (1.0 - t) + 8.0 * (y / 160.0).sin() * t]
        };
        for turned in [false, true] {
            let mut page = page(bent, 0.0);
            if turned {
                page = image::imageops::rotate90(&page);
            }
            let before = off(&page);
            let shift = find(&page).expect("there is enough print");
            let (flat, _) = shifted(&page, &shift);
            let after = off(&flat);
            for (before, after) in before.iter().zip(after) {
                let (before, after) = (before.unwrap(), after.unwrap());
                assert!(after < 0.005 && after < before / 2.0, "turned {turned}: {before} to {after}");
            }
        }
    }

    #[test]
    fn handwriting_and_blank_paper_stay_as_they_are() {
        assert_eq!(find(&page(|p| p, 7.0)), None);
        assert_eq!(find(&RgbImage::from_pixel(700, 1000, image::Rgb([240, 236, 230]))), None);
    }
}
