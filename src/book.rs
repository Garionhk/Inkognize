//! Open books. Their pages are curved, so four corners don't describe them.
//!
//! Where the pages dive into the fold, the edge of the book has a notch. It
//! shows the fold, even when a hand covers its other end or a shadow lies
//! beside it. The curved edges then tell how each page is bent: lines from
//! the top edge to the bottom edge are straight on paper and equally long, so
//! a shorter one is further away.

use image::{
    RgbImage,
    imageops::{self, FilterType},
};
use serde::{Deserialize, Serialize};

use crate::{
    flat::{self, Shift},
    imaging::{self, Point, Projection, Quad, Whole},
    light,
    sheet::{self, Seen},
};

/// Longest side of the picture in which edges are looked for.
const SIZE: u32 = 800;
/// Depth of the notch, as a share of the width of the book. Curved books have
/// 0.04 and more, flat ones and single sheets less than 0.008.
const NOTCH: f32 = 0.012;
/// Lines from top to bottom on each page.
const LINES: usize = 40;

/// The curved shape of a page. Its points are relative to the corners of the
/// page, so moving a corner by hand moves the shape too.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bend {
    /// Lines from the left to the right of the page.
    lines: Vec<Line>,
    /// Width / height of the flat page.
    shape: f32,
    /// Quarter turns to the right that the user made since.
    turn: usize,
    /// What is left to do for straight lines of print.
    #[serde(default)]
    shift: Option<Shift>,
    /// The page as a sheet in space, where print was enough to tell: rows of
    /// places from the top, with as many as there are `lines`.
    #[serde(default)]
    mesh: Option<Vec<Vec<Point>>>,
    /// How far the paper is turned away at each of these places.
    #[serde(default)]
    slopes: Option<Vec<Vec<Point>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Line {
    /// Where the line is on the flat page, from 0 to 1.
    at: f32,
    top: Point,
    bottom: Point,
    /// How far its middle is from halfway, since it leans away from the camera.
    middle: f32,
}

impl Bend {
    /// The same shape after the corners were moved or named in another order.
    pub fn moved(&self, from: &Quad, to: &Quad) -> Self {
        let off = |turn: usize| (0..4).map(|i| far(to.0[(i + turn) % 4], from.0[i])).sum::<f32>();
        let turn = (0..4).min_by(|&a, &b| off(a).total_cmp(&off(b))).unwrap();
        Self { turn: (self.turn + turn) % 4, ..self.clone() }
    }

    /// The curved edges of the page, from its first corner around it, relative
    /// to the corners as they are named.
    pub fn outline(&self) -> Vec<Point> {
        let around = self.lines.iter().map(|l| l.top).chain(self.lines.iter().rev().map(|l| l.bottom));
        around
            .map(|p| (0..self.turn).fold(p, |[x, y], _| [1.0 - y, x]))
            .collect()
    }

    /// Unroll the page. The longest side becomes at most `size`.
    pub fn flatten(&self, photo: &RgbImage, quad: &Quad, size: f32) -> RgbImage {
        let (w, h) = (photo.width() as f32, photo.height() as f32);
        let mut corners = quad.0;
        corners.rotate_left(self.turn);
        let map = Projection::new(&corners.map(|[x, y]| [x * w, y * h]));
        let lines: Vec<Line> =
            self.lines.iter().map(|l| Line { top: map.at(l.top[0], l.top[1]), bottom: map.at(l.bottom[0], l.bottom[1]), ..*l }).collect();
        let height = lines.iter().map(|l| far(l.top, l.bottom)).fold(8.0, f32::max);
        let [wider, higher] = self.shift.as_ref().map_or([1.0; 2], |s| s.size);
        let (width, height) = (height * self.shape * wider, height * higher);
        let scale = (size / height.max(width)).min(1.0);
        if scale < 0.6 {
            let small = imaging::fit(photo, (w.max(h) * scale) as u32);
            return self.flatten(&small, quad, size);
        }
        let (out_w, out_h) = ((width * scale).max(8.0) as u32, (height * scale).max(8.0) as u32);
        const FINE: usize = 4096;
        let across: Vec<Line> = (0..=FINE).map(|i| between(&lines, i as f32 / FINE as f32)).collect();
        let mesh: Option<Vec<Vec<Point>>> =
            self.mesh.as_ref().map(|m| m.iter().map(|r| r.iter().map(|p| map.at(p[0], p[1])).collect()).collect());
        let place = |[u, v]: Point| {
            let [px, py] = if let Some(mesh) = &mesh {
                in_mesh(mesh, &lines, [u, v])
            } else {
                let line = &across[(u * FINE as f32) as usize];
                mix(line.top, line.bottom, v - 4.0 * v * (1.0 - v) * line.middle)
            };
            imaging::sample(photo, px - 0.5, py - 0.5)
        };
        let flat = RgbImage::from_fn(out_w, out_h, |x, y| {
            let p = [(x as f32 + 0.5) / out_w as f32, (y as f32 + 0.5) / out_h as f32];
            match &self.shift {
                Some(shift) => flat::color(shift.at(p), place),
                None => place(p),
            }
        });
        quarter_turns(&flat, self.turn)
    }
}

impl Bend {
    /// The unrolled page in even light, if its shape in space is known.
    pub fn relight(&self, flat: RgbImage) -> RgbImage {
        let Some(slopes) = &self.slopes else { return flat };
        let upright = quarter_turns(&flat, 4 - self.turn % 4);
        quarter_turns(&light::even(&upright, |p| in_mesh(slopes, &self.lines, p)), self.turn)
    }
}

fn in_mesh(mesh: &[Vec<Point>], lines: &[Line], [u, v]: Point) -> Point {
    let i = lines.partition_point(|l| l.at <= u).clamp(1, lines.len() - 1);
    let t = (u - lines[i - 1].at) / (lines[i].at - lines[i - 1].at).max(1e-6);
    let y = v.max(0.0) * (mesh.len() - 1) as f32;
    let j = (y as usize).min(mesh.len() - 2);
    let row = |j: usize| mix(mesh[j][i - 1], mesh[j][i], t);
    mix(row(j), row(j + 1), y - j as f32)
}

fn between(lines: &[Line], at: f32) -> Line {
    let i = lines.partition_point(|l| l.at <= at).clamp(1, lines.len() - 1);
    let (a, b) = (&lines[i - 1], &lines[i]);
    let t = ((at - a.at) / (b.at - a.at).max(1e-6)).clamp(0.0, 1.0);
    Line { at, top: mix(a.top, b.top, t), bottom: mix(a.bottom, b.bottom, t), middle: a.middle + (b.middle - a.middle) * t }
}

fn mix(a: Point, b: Point, t: f32) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

pub(crate) fn far(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn quarter_turns(image: &RgbImage, turns: usize) -> RgbImage {
    match turns % 4 {
        0 => image.clone(),
        1 => imageops::rotate90(image),
        2 => imageops::rotate180(image),
        _ => imageops::rotate270(image),
    }
}

/// A place in a picture turned by `turns` quarters to the right, in the picture before.
fn turned_back([x, y]: Point, turns: usize) -> Point {
    match turns % 4 {
        0 => [x, y],
        1 => [y, 1.0 - x],
        2 => [1.0 - x, 1.0 - y],
        _ => [1.0 - y, x],
    }
}

/// A page in a photo: its corners, and its shape if it is curved.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    pub quad: Quad,
    pub bend: Option<Bend>,
}

impl From<Quad> for Cut {
    fn from(quad: Quad) -> Self {
        Self { quad, bend: None }
    }
}

/// The left and right page of a curved book, and whether all of them is in the
/// photo. `None` when there is no such book.
pub fn find(photo: &RgbImage) -> Option<([Cut; 2], Whole)> {
    let small = imaging::fit(photo, SIZE);
    let (mut mask, parted) = paper(&small, 1.0)?;
    if parted {
        // A dark shadow in the fold, but still brighter than the table.
        mask = paper(&small, 0.35)?.0;
    }
    let (turn, (pages, whole)) = look(&small, &mask)?;

    // Lines run away from the notch. Tell which end is the top of the book.
    let mut pages = pages.map(|p| p.turned_back(turn));
    match turn {
        0 => {}
        2 => pages = upside_down(pages),
        _ => {
            // Phones are mostly turned to the left. The top of the book is then on the right.
            if turn == 1 {
                pages = upside_down(pages);
            }
            if imaging::top_left_filled(&side_by_side(photo, &pages)) < -0.1 {
                pages = upside_down(pages);
            }
        }
    }
    let middles = follow_rows(photo, &mut pages);
    let [left, right] = pages;
    let mut cuts = [left.cut(middles[0]), right.cut(middles[1])];
    for Cut { quad, bend } in &mut cuts {
        if let Some(bend) = bend {
            bend.shift = flat::find(&bend.flatten(photo, quad, flat::TRACED));
        }
    }
    if let Some(better) = in_space(photo, &cuts) {
        cuts = better;
    }
    cuts.iter().all(|c| c.quad.is_sane()).then_some((cuts, whole))
}

/// The same pages as sheets of paper in space. `None` when there isn't enough
/// print to tell their shape, or when it doesn't get straighter that way.
fn in_space(photo: &RgbImage, cuts: &[Cut; 2]) -> Option<[Cut; 2]> {
    let (w, h) = (photo.width() as f32, photo.height() as f32);
    let print = |cut: &Cut| {
        let bend = cut.bend.as_ref()?;
        let plain = Bend { shift: None, ..bend.clone() };
        flat::printed(&plain.flatten(photo, &cut.quad, flat::TRACED), bend.shift.as_ref())
    };
    let before = cuts.each_ref().map(print);
    let seen = |side: usize| {
        let Cut { quad, bend } = &cuts[side];
        let bend = bend.as_ref()?;
        let map = Projection::new(&quad.0.map(|[x, y]| [x * w, y * h]));
        let to = |p: Point| map.at(p[0], p[1]);
        let place = |&[u, v]: &Point| {
            let line = between(&bend.lines, u);
            mix(to(line.top), to(line.bottom), v - 4.0 * v * (1.0 - v) * line.middle)
        };
        let places = |lines: &Vec<Vec<Point>>| lines.iter().map(|l| l.iter().map(place).collect()).collect();
        let print = before[side].as_ref();
        let mut seen = Seen {
            top: bend.lines.iter().map(|l| to(l.top)).collect(),
            bottom: bend.lines.iter().map(|l| to(l.bottom)).collect(),
            level: print.map_or(Vec::new(), |p| places(&p.level)),
            upright: print.map_or(Vec::new(), |p| places(&p.upright)),
            vertical: print.is_some_and(|p| p.vertical),
        };
        if side == 0 {
            seen.top.reverse();
            seen.bottom.reverse();
        }
        Some(seen)
    };
    let meshes = sheet::find(&[seen(0)?, seen(1)?], [w, h])?;
    let mut side = 0;
    let after = meshes.map(|mut mesh| {
        if side == 0 {
            mesh.rows.iter_mut().chain(&mut mesh.slopes).for_each(|r| r.reverse());
            mesh.at.reverse();
            mesh.at.iter_mut().for_each(|v| *v = 1.0 - *v);
        }
        side += 1;
        let share = |p: Point| [p[0] / w, p[1] / h];
        let (first, last) = (&mesh.rows[0], &mesh.rows[mesh.rows.len() - 1]);
        let n = first.len() - 1;
        let quad = Quad([first[0], first[n], last[n], last[0]].map(|p| share(p).map(|v| v.clamp(0.0, 1.0))));
        let map = Projection::new(&quad.0).back();
        let round = |v: f32| (v * 20_000.0).round() / 20_000.0;
        let rows: Vec<Vec<Point>> = mesh.rows.iter().map(|r| r.iter().map(|&p| { let [x, y] = share(p); map.at(x, y).map(round) }).collect()).collect();
        let slopes = mesh.slopes.iter().map(|r| r.iter().map(|p| p.map(|v| (v * 1000.0).round() / 1000.0)).collect()).collect();
        let lines = (0..=n).map(|i| Line { at: mesh.at[i], top: rows[0][i], bottom: rows[rows.len() - 1][i], middle: 0.0 }).collect();
        Cut { quad, bend: Some(Bend { lines, shape: mesh.shape, turn: 0, shift: None, mesh: Some(rows), slopes: Some(slopes) }) }
    });
    let good = before.iter().zip(&after).all(|(before, after)| match (before, print(after)) {
        (Some(before), Some(after)) => after.as_good_as(before),
        // Few letters aren't always found again.
        (before, _) => before.as_ref().is_none_or(|b| b.level.len() + b.upright.len() < 5),
    });
    good.then_some(after)
}

/// The pages, in the photo turned by some quarters.
fn look(small: &RgbImage, paper: &[u8]) -> Option<(usize, ([Page; 2], Whole))> {
    // The notch can be at any side: photos lie on their side, and hands hold
    // the book at the top or at the bottom.
    let mut views: Vec<(usize, View)> = (0..4).filter_map(|turn| Some((turn, View::new(small, paper, turn)?))).collect();
    views.sort_by(|a, b| b.1.notch.total_cmp(&a.1.notch));
    views.iter().find_map(|(turn, view)| Some((*turn, view.pages()?)))
}

/// Paper is bright and has little color. Skin has more. `share` lowers the
/// limit towards the table. Also tells whether it is in two similar pieces.
fn paper(small: &RgbImage, share: f32) -> Option<(Vec<u8>, bool)> {
    let (w, h) = (small.width() as usize, small.height() as usize);
    let least: Vec<u8> = small.pixels().map(|p| p.0.into_iter().min().unwrap()).collect();
    let blurred = imaging::box_blur(&least, w, h, 2);
    let limit = imaging::otsu(&blurred);
    let mut table: Vec<f32> = blurred.iter().filter(|v| **v <= limit).map(|&v| f32::from(v)).collect();
    if table.is_empty() {
        return None;
    }
    let table = imaging::median(&mut table);
    let limit = (table + (f32::from(limit) - table) * share) as u8;
    let bright: Vec<bool> = imaging::box_blur(&least, w, h, 1).iter().map(|&v| v > limit).collect();
    let color: Vec<f32> = small.pixels().zip(&least).map(|(p, &least)| 1.0 - f32::from(least) / f32::from(p.0.into_iter().max().unwrap().max(1))).collect();
    let mut of_paper: Vec<f32> = color.iter().zip(&bright).filter(|(_, b)| **b).map(|(c, _)| *c).collect();
    if of_paper.len() < w * h / 20 {
        return None;
    }
    let usual = imaging::median(&mut of_paper);
    let mask: Vec<u8> = bright.iter().zip(&color).map(|(&b, &c)| u8::from(b && c < usual + 0.2)).collect();
    let spread = |mask: &[u8], radius, grow| imaging::spread_value(mask, w, h, radius, grow);
    let mask = spread(&spread(&mask, 2, true), 2, false);
    let mask = spread(&spread(&mask, 4, false), 4, true);
    let mut pieces = imaging::components(&mask, w, h);
    pieces.sort_by_key(|c| std::cmp::Reverse(c.pixels.len()));
    let parted = pieces.get(1).is_some_and(|second| second.pixels.len() * 2 > pieces[0].pixels.len());
    let book = pieces.into_iter().next()?;
    if book.pixels.len() < w * h / 12 {
        return None;
    }
    let mut out = vec![0; mask.len()];
    for i in book.pixels {
        out[i] = 1;
    }
    Some((out, parted))
}

/// The book with one of its sides up.
struct View {
    small: RgbImage,
    top: Vec<f32>,
    bottom: Vec<f32>,
    left: Vec<f32>,
    right: Vec<f32>,
    /// First and last column with paper.
    ends: [usize; 2],
    notch: f32,
    fold: usize,
}

impl View {
    /// `None` when there is no notch in this side.
    fn new(small: &RgbImage, paper: &[u8], turn: usize) -> Option<Self> {
        let mask = RgbImage::from_fn(small.width(), small.height(), |x, y| image::Rgb([paper[(y * small.width() + x) as usize]; 3]));
        let (small, mask) = (quarter_turns(small, turn), quarter_turns(&mask, turn));
        let (w, h) = (small.width(), small.height());
        let on = |x: u32, y: u32| mask.get_pixel(x, y).0[0] == 1;
        let top: Vec<f32> = (0..w).map(|x| (0..h).find(|&y| on(x, y)).map_or(f32::NAN, |y| y as f32)).collect();
        let bottom: Vec<f32> = (0..w).map(|x| (0..h).rev().find(|&y| on(x, y)).map_or(f32::NAN, |y| y as f32 + 1.0)).collect();
        let left = (0..h).map(|y| (0..w).find(|&x| on(x, y)).map_or(f32::NAN, |x| x as f32)).collect();
        let right = (0..h).map(|y| (0..w).rev().find(|&x| on(x, y)).map_or(f32::NAN, |x| x as f32 + 1.0)).collect();
        // One piece, so every column between has paper.
        let ends = [top.iter().position(|v| v.is_finite())?, top.iter().rposition(|v| v.is_finite())? + 1];
        let width = ends[1] - ends[0];
        let beside = width * 8 / 100;
        let columns: Vec<usize> = inner(ends);
        let bare = bare(&small, &columns, &top, -1.0, width);
        let shows = |x: usize| columns.binary_search(&x).is_ok_and(|i| bare[i]);
        let kink = |x: usize| (top[x] - 0.5 * (top[x - beside] + top[x + beside])) / width as f32;
        let fold = (ends[0] + width / 4..ends[1] - width / 4).filter(|&x| shows(x)).max_by(|&a, &b| kink(a).total_cmp(&kink(b)))?;
        let notch = kink(fold);
        (notch >= NOTCH).then_some(Self { small, top, bottom, left, right, ends, notch, fold })
    }

    /// Both pages as lines that start at the side with the notch.
    fn pages(&self) -> Option<([Page; 2], Whole)> {
        let (w, h) = (self.small.width() as f32, self.small.height() as f32);
        let columns = inner(self.ends);
        let width = self.ends[1] - self.ends[0];
        let typical = |edge: &[f32]| imaging::median(&mut columns.iter().map(|&x| edge[x]).collect::<Vec<_>>());
        let (y0, y1) = (typical(&self.top), typical(&self.bottom));
        let tall = y1 - y0;
        if tall < 80.0 || width < 160 {
            return None;
        }
        let rows: Vec<usize> = ((y0 + 0.15 * tall) as usize..(y1 - 0.15 * tall) as usize).collect();
        let sides = [side_line(&rows, &self.left)?, side_line(&rows, &self.right)?];
        let often = |out: &dyn Fn(usize) -> bool, of: &[usize]| of.iter().filter(|&&i| out(i)).count() * 5 > of.len();
        let cut = [often(&|y| self.left[y] < 2.0, &rows), often(&|y| self.right[y] > w - 2.0, &rows)];
        let cut_across = often(&|x| self.top[x] < 2.0, &columns) || often(&|x| self.bottom[x] > h - 2.0, &columns);

        // The fold points to where both sides meet.
        let [(la, lb), (ra, rb)] = sides;
        let notch = [self.fold as f32, self.top[self.fold]];
        let (lean, reach) = if cut == [false; 2] {
            let lean = if (lb - rb).abs() < 1e-3 {
                (lb + rb) / 2.0
            } else {
                let y = (ra - la) / (lb - rb);
                (notch[0] - (la + lb * y)) / (notch[1] - y)
            };
            (lean, 0.05)
        } else {
            (if cut[1] { lb } else { rb } * 0.4, 0.12)
        };
        // Its shadow tells the rest.
        let (sw, sh) = (self.small.width() as usize, self.small.height() as usize);
        let least: Vec<u8> = self.small.pixels().map(|p| p.0.into_iter().min().unwrap()).collect();
        let gray = imaging::box_blur(&least, sw, sh, 1);
        let mut best = (f32::MIN, lean, 0.0);
        for step in -(reach / 0.004) as i32..=(reach / 0.004) as i32 {
            for off in [-3.0, -1.5, 0.0, 1.5, 3.0] {
                let slope = lean + step as f32 * 0.004;
                let from = [notch[0] + off, notch[1] + 3.0];
                let dark = shade(&gray, sw, sh, from, [from[0] + slope * tall, from[1] + tall]) - 20.0 * (slope - lean).abs();
                if dark > best.0 {
                    best = (dark, slope, off);
                }
            }
        }
        let (slope, x) = (best.1, notch[0] + best.2);

        let ends = [self.ends[0] as f32 - 5.0, self.ends[1] as f32 + 5.0];
        // The border of the photo is no edge.
        let shown = |edge: &[f32], out: f32| -> Vec<bool> {
            let bare = bare(&self.small, &columns, edge, out, width);
            columns.iter().zip(bare).map(|(&c, bare)| bare && (2.0..=h - 2.0).contains(&edge[c])).collect()
        };
        let top = Edge::fit(&columns, &self.top, &shown(&self.top, -1.0), [ends[0], x, ends[1]], None)?;
        let start = [x, top.at(x)];
        let near_fold = |c: usize| (c as f32 - x - slope * tall).abs() < 0.06 * width as f32;
        // Two lines known best: at height y0, and how much they lean.
        let at_top = |(a, b): (f32, f32)| (a + b * y0, b);
        let fold = (x + slope * (y0 - start[1]), slope);
        let known = match cut {
            [false, false] => [at_top(sides[0]), at_top(sides[1])],
            [true, _] => [fold, at_top(sides[1])],
            [_, true] => [at_top(sides[0]), fold],
        };
        let rays = Rays::new(known, y0, [w, h]);
        let mut visible = shown(&self.bottom, 1.0);
        let beside: Vec<bool> = columns.iter().zip(&visible).filter(|(c, _)| near_fold(**c)).map(|(_, v)| *v).collect();
        let fold_shown = beside.iter().filter(|v| **v).count() * 2 > beside.len();
        let seen: Vec<Point> = columns.iter().zip(&visible).filter(|(_, v)| **v).map(|(&c, _)| [c as f32, self.bottom[c]]).collect();
        let expected = rays.opposite(&top, ends, &seen);
        if expected.is_none() {
            // Better the border of the photo than nothing.
            visible = bare(&self.small, &columns, &self.bottom, 1.0, width);
        }
        let bottom = Edge::fit(&columns, &self.bottom, &visible, [ends[0], x + slope * tall, ends[1]], expected.as_deref())?;
        let end = bottom.meet(start, [slope * tall, tall]);
        let mut pages = Vec::new();
        for (a, b) in sides {
            let corner = |edge: &Edge, mut y: f32| {
                for _ in 0..20 {
                    y = edge.at(a + b * y);
                }
                [a + b * y, y]
            };
            let last = (corner(&top, y0), corner(&bottom, y1));
            let lines: Vec<(Point, Point)> = (0..=LINES)
                .map(|i| {
                    // Closer together at the fold, where the page bends most.
                    let t = (i as f32 / LINES as f32).powf(1.4);
                    let x = start[0] + (last.0[0] - start[0]) * t;
                    let from = [x, top.at(x)];
                    match i {
                        0 => (start, end),
                        LINES => last,
                        _ => (from, bottom.meet(from, [(slope + (b - slope) * t) * tall, tall])),
                    }
                })
                .collect();
            let mut page = Page::new(&lines, w, h)?;
            page.hidden = (!fold_shown).then_some(End::Bottom);
            pages.push(page);
        }
        let right = pages.pop()?;
        let mut left = pages.pop()?;
        left.mirror();
        // Both pages of a book are equally wide, but one can be cut off.
        let ratio = left.width / right.width;
        if !(0.6..1.67).contains(&ratio) || !(0.35..1.8).contains(&left.width) || !(0.35..1.8).contains(&right.width) {
            return None;
        }
        Some(([left, right], if cut_across || cut != [false; 2] { Whole::Cut } else { Whole::Yes }))
    }
}

/// The lines of a page from top to bottom. They are parallel on paper, so in
/// the photo they all point to one place, or are parallel too.
///
/// The top edge is the same curve as the bottom edge, moved along these lines.
/// That makes the bottom edge known from the top one, except for its distance.
struct Rays {
    /// One line at the height `y0`, and how much it leans.
    x: f32,
    lean: f32,
    y0: f32,
    /// 1 / distance from `y0` to the place where they meet.
    closing: f32,
    middle: Point,
    focal: f32,
}

impl Rays {
    fn new([(x1, lean1), (x2, lean2)]: [(f32, f32); 2], y0: f32, [w, h]: Point) -> Self {
        let closing = (lean1 - lean2) / (x2 - x1).max(1.0);
        Self { x: x1, lean: lean1, y0, closing, middle: [w / 2.0, h / 2.0], focal: FOCAL * w.max(h) }
    }

    /// Where the line through a point is at the height `y0`, and its lean.
    fn through(&self, [x, y]: Point) -> (f32, f32) {
        let y = y - self.y0;
        let start = (x - y * (self.lean + self.closing * self.x)) / (1.0 - self.closing * y);
        (start, self.lean - self.closing * (start - self.x))
    }

    /// How near the camera is to a point of the top edge, up to a factor. The
    /// plane of that edge is at right angles to the lines, which tells its tilt.
    fn nearness(&self, [x, y]: Point) -> f32 {
        let [cx, cy] = self.middle;
        (self.closing * (self.x - cx) + self.lean) * (x - cx)
            + (1.0 + self.closing * (self.y0 - cy)) * (y - cy)
            + self.closing * self.focal * self.focal
    }

    /// The whole bottom edge, from the top edge and the parts that are seen.
    fn opposite(&self, top: &Edge, [from, to]: Point, seen: &[Point]) -> Option<Vec<Point>> {
        if seen.len() < 16 {
            return None;
        }
        let wide = to - from;
        let scale = self.nearness([(from + to) / 2.0, self.y0]).abs().max(wide * 0.05);
        // The nearness decides, and a little of anything else that is linear,
        // since the lens and the middle of the photo are only guessed.
        let terms = |p: Point| {
            [self.nearness(p) / scale, 1.0, (p[0] - (from + to) / 2.0) / wide, (p[1] - self.y0) / wide].map(f64::from)
        };
        let points: Vec<([f64; 4], f64)> = seen
            .iter()
            .map(|&p| {
                let (start, lean) = self.through(p);
                let down = p[1] - self.y0;
                let above = top.meet([start, self.y0], [lean * down, down]);
                let long = (p[1] - above[1]) / (1.0 - self.closing * down);
                (terms(above), f64::from(long))
            })
            .collect();
        let mut weights = vec![1.0; points.len()];
        let mut found = [0.0; 4];
        for round in 0..12 {
            let mut left = vec![[0.0; 4]; 4];
            let mut right = [0.0; 4];
            for ((t, long), weight) in points.iter().zip(&weights) {
                for a in 0..4 {
                    right[a] += weight * t[a] * long;
                    (0..4).for_each(|b| left[a][b] += weight * t[a] * t[b]);
                }
            }
            for (i, row) in left.iter_mut().enumerate() {
                row[i] += if i == 0 { 1e-6 } else { 0.004 * points.len() as f64 };
            }
            found = solve(left, right)?;
            let trust = (12.0 * 0.7f64.powi(round)).max(2.0);
            for ((t, long), weight) in points.iter().zip(&mut weights) {
                let off = (long - (0..4).map(|i| t[i] * found[i]).sum::<f64>()) / trust;
                *weight = 1.0 / (1.0 + off * off);
            }
        }
        let below = |i: usize| {
            let x = from + wide * i as f32 / 100.0;
            let p = [x, top.at(x)];
            let long: f64 = terms(p).iter().zip(&found).map(|(t, f)| t * f).sum();
            let long = long as f32;
            let down = long * (1.0 - self.closing * (p[1] - self.y0)) / (1.0 + self.closing * long);
            [x + self.through(p).1 * down, p[1] + down]
        };
        let edge: Vec<Point> = (0..=100).map(below).collect();
        // From left to right, or the guess is no edge.
        edge.windows(2).all(|p| p[0][0] < p[1][0] && p[1][1].is_finite()).then_some(edge)
    }
}

/// Usual distance of the lens for phones, in longest sides of the photo. It matters little.
const FOCAL: f32 = 0.75;

/// Columns without the outermost ones, where the corners are.
fn inner([from, to]: [usize; 2]) -> Vec<usize> {
    let edge = (to - from) / 20;
    (from + edge..to - edge).collect()
}

/// Which columns show the edge of the paper, and not a finger on it.
/// `out` is the direction away from the book.
fn bare(small: &RgbImage, columns: &[usize], edge: &[f32], out: f32, width: usize) -> Vec<bool> {
    let (w, h) = (small.width() as i32, small.height() as i32);
    // Skin is redder than the table.
    let red: Vec<f32> = columns
        .iter()
        .map(|&x| {
            let y = ((edge[x] + out * 8.0) as i32).clamp(0, h - 1);
            let mut sum = 0;
            for (dx, dy) in (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (dx, dy))) {
                let [r, _, b] = small.get_pixel((x as i32 + dx).clamp(0, w - 1) as u32, (y + dy).clamp(0, h - 1) as u32).0;
                sum += i32::from(r) - i32::from(b);
            }
            sum as f32 / 9.0
        })
        .collect();
    let usual = imaging::median(&mut red.clone());
    let mut covered: Vec<bool> = red.iter().map(|&v| v > usual + 22.0).collect();
    // A finger begins and ends with a step.
    let inwards = |i: usize, from: usize| (edge[columns[i]] - edge[columns[from]]) * out < -4.0;
    let mut i = 0;
    while i + 1 < columns.len() {
        if inwards(i + 1, i) {
            let end = (i + 1..columns.len()).find(|&j| !inwards(j, i)).unwrap_or(columns.len() - 1);
            if (end - i) * 5 < width {
                covered[i..=end].fill(true);
                i = end;
                continue;
            }
        }
        i += 1;
    }
    (0..covered.len()).map(|i| !covered[i.saturating_sub(4)..(i + 5).min(covered.len())].contains(&true)).collect()
}

/// A side of the book as x = a + b * y, without fingers and stacked pages.
fn side_line(rows: &[usize], side: &[f32]) -> Option<(f32, f32)> {
    let points: Vec<(f32, f32)> = rows.iter().map(|&y| (y as f32, side[y])).filter(|p| p.1.is_finite()).collect();
    let mut used = points.clone();
    let mut line = (0.0, 0.0);
    for _ in 0..12 {
        if used.len() < 10 {
            return None;
        }
        let n = used.len() as f32;
        let (my, mx) = (used.iter().map(|p| p.0).sum::<f32>() / n, used.iter().map(|p| p.1).sum::<f32>() / n);
        let along = used.iter().map(|p| (p.0 - my).powi(2)).sum::<f32>();
        let b = used.iter().map(|p| (p.0 - my) * (p.1 - mx)).sum::<f32>() / along.max(1e-3);
        line = (mx - b * my, b);
        let off = |p: &(f32, f32)| (p.1 - line.0 - line.1 * p.0).abs();
        let limit = imaging::median(&mut used.iter().map(off).collect::<Vec<_>>()) * 3.0 + 1.0;
        used = points.iter().filter(|p| off(p) < limit).copied().collect();
    }
    Some(line)
}

/// How much darker a line is than both sides of it.
fn shade(gray: &[u8], w: usize, h: usize, from: Point, to: Point) -> f32 {
    let long = far(from, to);
    let beside = [(to[1] - from[1]) / long, (from[0] - to[0]) / long];
    let at = |p: Point, off: f32| {
        let x = (p[0] + beside[0] * off).clamp(0.0, w as f32 - 1.001);
        let y = (p[1] + beside[1] * off).clamp(0.0, h as f32 - 1.001);
        let (i, tx, ty) = (y as usize * w + x as usize, x.fract(), y.fract());
        let v = |i: usize| f32::from(gray[i.min(gray.len() - 1)]);
        (v(i) * (1.0 - tx) + v(i + 1) * tx) * (1.0 - ty) + (v(i + w) * (1.0 - tx) + v(i + w + 1) * tx) * ty
    };
    let one = |i: usize| {
        let p = mix(from, to, 0.03 + 0.77 * i as f32 / 59.0);
        ((at(p, -5.0) + at(p, 5.0)) / 2.0 - at(p, 0.0)).clamp(-4.0, 12.0)
    };
    (0..60).map(one).sum::<f32>() / 60.0
}

/// Straight pieces on each side of the fold.
const PIECES: usize = 24;
const KNOTS: usize = 2 * PIECES + 1;

/// The top or bottom edge: smooth, except for a corner at the fold.
struct Edge {
    x: [f32; KNOTS],
    y: [f32; KNOTS],
}

impl Edge {
    /// Follow the edge where it is `shown`. With an `expected` edge only the
    /// difference to it is fitted, which is small, but not nothing: a hand bends
    /// the page where it presses.
    fn fit(columns: &[usize], edge: &[f32], shown: &[bool], [from, fold, to]: [f32; 3], expected: Option<&[Point]>) -> Option<Self> {
        let x: [f32; KNOTS] = std::array::from_fn(|i| {
            if i <= PIECES { from + (fold - from) * i as f32 / PIECES as f32 } else { fold + (to - fold) * (i - PIECES) as f32 / PIECES as f32 }
        });
        let guess = |x: f32| {
            let Some(points) = expected else { return 0.0 };
            let i = points.partition_point(|p| p[0] <= x).clamp(1, points.len() - 1);
            let (a, b) = (points[i - 1], points[i]);
            a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0])
        };
        // Bending costs less near the fold, since pages bend there.
        let mut stiff = vec![[0.0f64; KNOTS]; KNOTS];
        for j in (1..KNOTS - 1).filter(|&j| j != PIECES) {
            let near = (j as f64 - PIECES as f64).abs() / PIECES as f64;
            let cost = (25.0 * (0.02 + 4.0 * near * near).min(1.0)).powi(2);
            for (a, ca) in [(j - 1, 1.0), (j, -2.0), (j + 1, 1.0)] {
                for (b, cb) in [(j - 1, 1.0), (j, -2.0), (j + 1, 1.0)] {
                    stiff[a][b] += cost * ca * cb;
                }
            }
        }
        if expected.is_some() {
            (0..KNOTS).for_each(|i| stiff[i][i] += 0.005);
        }
        let edge: Vec<f32> = columns.iter().map(|&c| edge[c] - guess(c as f32)).collect();
        let mut fitted = Self { x, y: [0.0; KNOTS] };
        let mut weights: Vec<f64> = shown.iter().map(|&b| f64::from(u8::from(b))).collect();
        // Least squares, then again with less trust in what is far off.
        for round in 0..12 {
            let mut left = stiff.clone();
            let mut right = [0.0f64; KNOTS];
            for ((&c, &edge), &weight) in columns.iter().zip(&edge).zip(&weights) {
                let (i, t) = fitted.place(c as f32);
                let t = f64::from(t);
                for (a, ca) in [(i, 1.0 - t), (i + 1, t)] {
                    right[a] += weight * ca * f64::from(edge);
                    left[a][i] += weight * ca * (1.0 - t);
                    left[a][i + 1] += weight * ca * t;
                }
            }
            fitted.y = solve(left, right)?.map(|v| v as f32);
            let trust = (8.0 * 0.7f32.powi(round)).max(1.5);
            for (((&c, &edge), &shown), weight) in columns.iter().zip(&edge).zip(shown).zip(&mut weights) {
                let off = (edge - fitted.at(c as f32)) / trust;
                *weight = if shown { f64::from(1.0 / (1.0 + off * off)) } else { 0.0 };
            }
        }
        fitted.y.iter_mut().zip(x).for_each(|(y, x)| *y += guess(x));
        Some(fitted)
    }

    fn place(&self, x: f32) -> (usize, f32) {
        let i = self.x.partition_point(|&k| k <= x).clamp(1, KNOTS - 1) - 1;
        (i, (x - self.x[i]) / (self.x[i + 1] - self.x[i]))
    }

    fn at(&self, x: f32) -> f32 {
        let (i, t) = self.place(x);
        let t = t.clamp(0.0, 1.0);
        self.y[i] * (1.0 - t) + self.y[i + 1] * t
    }

    /// Where a line crosses this edge.
    fn meet(&self, from: Point, way: Point) -> Point {
        let at = |t: f32| [from[0] + t * way[0], from[1] + t * way[1]];
        let (mut low, mut high) = (-0.3, 1.6);
        for _ in 0..40 {
            let middle = (low + high) / 2.0;
            let [x, y] = at(middle);
            if y > self.at(x) { high = middle } else { low = middle }
        }
        at(low)
    }
}

/// Solve a symmetric system of equations.
pub(crate) fn solve<const N: usize>(mut a: Vec<[f64; N]>, mut b: [f64; N]) -> Option<[f64; N]> {
    for i in 0..N {
        let pivot = (i..N).max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()))?;
        a.swap(i, pivot);
        b.swap(i, pivot);
        if a[i][i].abs() < 1e-9 {
            return None;
        }
        let row = a[i];
        for j in i + 1..N {
            let factor = a[j][i] / row[i];
            if factor != 0.0 {
                a[j].iter_mut().zip(&row).for_each(|(v, r)| *v -= factor * r);
                b[j] -= factor * b[i];
            }
        }
    }
    for i in (0..N).rev() {
        let known: f64 = (i + 1..N).map(|j| a[i][j] * b[j]).sum();
        b[i] = (b[i] - known) / a[i][i];
    }
    Some(b)
}

/// A page as lines from top to bottom, with places from 0 to 1 in the photo.
#[derive(Clone)]
struct Page {
    lines: Vec<(Point, Point)>,
    /// Distance from the left of the flat page, from 0 to 1.
    at: Vec<f32>,
    /// How much shorter each line looks than the one at the outer side.
    shorter: Vec<f32>,
    /// Width of the flat page, if its height is 1.
    width: f32,
    /// The end of the fold that is covered, so its place is only estimated.
    hidden: Option<End>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    Top,
    Bottom,
}

impl Page {
    /// From lines in a picture of this size, beginning at the fold.
    fn new(lines: &[(Point, Point)], w: f32, h: f32) -> Option<Self> {
        let focal = FOCAL * w.max(h);
        // Every line is 1 long, so its size in the picture tells its distance.
        let places: Vec<[f32; 3]> = lines
            .iter()
            .map(|&(a, b)| {
                let long = far(a, b).max(1.0);
                let [x, y] = mix(a, b, 0.5);
                [(x - w / 2.0) / long, (y - h / 2.0) / long, focal / long]
            })
            .collect();
        let mut at = vec![0.0];
        for pair in places.windows(2) {
            let flat = (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
            // Pages aren't steeper than this.
            let deep = (pair[1][2] - pair[0][2]).abs().min(1.2 * flat);
            at.push(at[at.len() - 1] + flat.hypot(deep));
        }
        let width = at[at.len() - 1];
        if !width.is_finite() || width <= 0.0 {
            return None;
        }
        at.iter_mut().for_each(|v| *v /= width);
        let outer = lines.last().map(|&(a, b)| far(a, b))?.max(1.0);
        let share = |p: Point| [p[0] / w, p[1] / h];
        Some(Self {
            lines: lines.iter().map(|&(a, b)| (share(a), share(b))).collect(),
            at,
            shorter: lines.iter().map(|&(a, b)| 1.0 - far(a, b) / outer).collect(),
            width,
            hidden: None,
        })
    }

    /// Start from the other side.
    fn mirror(&mut self) {
        self.lines.reverse();
        self.shorter.reverse();
        self.at.reverse();
        self.at.iter_mut().for_each(|v| *v = 1.0 - *v);
    }

    fn turned_back(mut self, turns: usize) -> Self {
        for (a, b) in &mut self.lines {
            (*a, *b) = (turned_back(*a, turns), turned_back(*b, turns));
        }
        self
    }

    /// Move the covered end of the fold outwards by a share of the height. The
    /// page follows as far as it bends.
    fn with_fold_end(&self, out: f32) -> Self {
        let mut page = self.clone();
        let most = self.shorter.iter().fold(0.0f32, |a, b| a.max(b.abs())).max(0.02);
        for ((top, bottom), shorter) in page.lines.iter_mut().zip(&self.shorter) {
            let far = 1.0 + out * shorter.abs() / most;
            match self.hidden {
                Some(End::Bottom) => *bottom = mix(*top, *bottom, far),
                Some(End::Top) => *top = mix(*bottom, *top, far),
                None => {}
            }
        }
        page
    }

    fn cut(&self, middle: f32) -> Cut {
        let (first, last) = (self.lines[0], self.lines[self.lines.len() - 1]);
        // A side can be just outside the photo.
        let quad = Quad([first.0, last.0, last.1, first.1].map(|p| p.map(|v| v.clamp(0.0, 1.0))));
        let map = Projection::new(&quad.0).back();
        let lines = self.lines.iter().zip(&self.at).zip(&self.shorter).map(|((&(top, bottom), &at), shorter)| Line {
            at,
            top: map.at(top[0], top[1]),
            bottom: map.at(bottom[0], bottom[1]),
            middle: middle * shorter,
        });
        Cut { quad, bend: Some(Bend { lines: lines.collect(), shape: self.width, turn: 0, shift: None, mesh: None, slopes: None }) }
    }

    fn flat(&self, photo: &RgbImage, middle: f32, size: f32) -> RgbImage {
        let cut = self.cut(middle);
        cut.bend.unwrap().flatten(photo, &cut.quad, size)
    }
}

/// The same book read from the other end.
fn upside_down([mut left, mut right]: [Page; 2]) -> [Page; 2] {
    for page in [&mut left, &mut right] {
        page.mirror();
        page.lines.iter_mut().for_each(|(a, b)| std::mem::swap(a, b));
        page.shorter.iter_mut().for_each(|v| *v = -*v);
        page.hidden = page.hidden.map(|end| if end == End::Top { End::Bottom } else { End::Top });
    }
    [right, left]
}

fn side_by_side(photo: &RgbImage, pages: &[Page; 2]) -> RgbImage {
    let mut out = RgbImage::new(1000, 700);
    for (page, x) in pages.iter().zip([0, 500]) {
        imageops::replace(&mut out, &imageops::resize(&page.flat(photo, 0.2, 700.0), 500, 700, FilterType::Triangle), x, 0);
    }
    out
}

/// Rows of writing run straight into the fold only when the page is unrolled
/// right. That tells how far the middles of lines are off, which is returned,
/// and where the fold ends under a hand.
fn follow_rows(photo: &RgbImage, pages: &mut [Page; 2]) -> [f32; 2] {
    const USUAL: f32 = 0.2;
    let small = imaging::fit(photo, 1400);
    let best = |out: f32, middles: &[f32]| {
        let one = |side: usize| {
            let page = pages[side].with_fold_end(out);
            let score = |m: f32| (straightness(&small, &page, side, m) - 0.3 * (m - USUAL).abs(), m);
            middles.iter().map(|&m| score(m)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap()
        };
        let [left, right] = [one(0), one(1)];
        // The edges are the better guess when the rows don't tell much.
        (left.0 + right.0 - 3.0 * out.abs(), out, [left.1, right.1])
    };
    let pick = |outs: &[f32], middles: &[f32]| outs.iter().map(|&out| best(out, middles)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    let mut out = 0.0;
    if pages[0].hidden.is_some() {
        out = pick(&[0.0, -0.045, -0.03, -0.015, 0.015, 0.03, 0.045, 0.06], &[0.0, 0.2, 0.4]).1;
        out = pick(&[out, out - 0.0075, out + 0.0075], &[0.0, 0.1, 0.2, 0.3, 0.4]).1;
    }
    let found = best(out, &[0.0, 0.1, 0.2, 0.3, 0.4, 0.5]);
    *pages = [0, 1].map(|side| pages[side].with_fold_end(out));
    found.2
}

/// How well rows of writing near the fold continue those further out, about 0 to 2.
fn straightness(small: &RgbImage, page: &Page, side: usize, middle: f32) -> f32 {
        let flat = page.flat(small, middle, 500.0);
        let (w, h) = (flat.width() as usize, flat.height() as usize);
        let least: Vec<u8> = flat.pixels().map(|p| p.0.into_iter().min().unwrap()).collect();
        let paper = imaging::box_blur(&least, w, h, 12);
        // Hands are at the bottom.
        let rows = h * 7 / 100..h * 82 / 100;
        let part = (w / 8).max(1);
        let mut ink = vec![vec![0.0f32; rows.len()]; 8];
        for (i, y) in rows.clone().enumerate() {
            for x in 0..part * 8 {
                ink[x / part][i] += (f32::from(paper[y * w + x]) - f32::from(least[y * w + x]) - 6.0).clamp(0.0, 40.0);
            }
        }
        for column in &mut ink {
            let raw = column.clone();
            let n = raw.len();
            for (i, v) in column.iter_mut().enumerate() {
                *v = [1.0, 4.0, 6.0, 4.0, 1.0].iter().enumerate().map(|(k, c)| c * raw[(i + k).saturating_sub(2).min(n - 1)]).sum::<f32>() / 16.0;
            }
            let mean = column.iter().sum::<f32>() / n as f32;
            column.iter_mut().for_each(|v| *v -= mean);
        }
        // The half at the fold against the outer half.
        let (near, away) = if side == 0 { (&ink[4..], &ink[..4]) } else { (&ink[..4], &ink[4..]) };
        let away: Vec<f32> = (0..rows.len()).map(|i| away.iter().map(|c| c[i]).sum()).collect();
        let together: f32 = near.iter().map(|c| c.iter().zip(&away).map(|(a, b)| a * b).sum::<f32>()).sum();
        let size = away.iter().map(|v| v * v).sum::<f32>() * near.iter().flatten().map(|v| v * v).sum::<f32>();
        together / (size + 1.0).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_follows_corners_moved_by_hand() {
        let photo = RgbImage::from_fn(400, 300, |x, y| image::Rgb([(x / 2) as u8, (y / 2) as u8, 0]));
        let quad = Quad([[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]]);
        let line = |at: f32| Line { at, top: [at, 0.0], bottom: [at, 1.0], middle: 0.0 };
        let bend = Bend { lines: vec![line(0.0), line(0.5), line(1.0)], shape: 1.2, turn: 0, shift: None, mesh: None, slopes: None };
        let start = |bend: &Bend, quad: &Quad| {
            let flat = bend.flatten(&photo, quad, 500.0);
            (flat.get_pixel(0, 0).0, flat.width() > flat.height())
        };
        assert_eq!(start(&bend, &quad), ([40, 30, 0], true));
        // Naming the bottom left corner first turns the page to the right.
        let Quad([a, b, c, d]) = quad;
        let right = Quad([d, a, b, c]);
        let turned = bend.moved(&quad, &right);
        let (pixel, wide) = start(&turned, &right);
        assert!(pixel[1] > 115 && pixel[0] < 45 && !wide, "{pixel:?}");
        // The first corner of the shape is now the second one of the page.
        assert_eq!((bend.outline()[0], turned.outline()[0]), ([0.0, 0.0], [1.0, 0.0]));
        // Turned back, with a corner a little further out.
        let back = Quad([[0.1, 0.1], b, c, d]);
        let pixel = start(&turned.moved(&right, &back), &back).0;
        assert!(pixel[0].abs_diff(20) < 3 && pixel[1].abs_diff(15) < 3, "{pixel:?}");
    }
}
