//! Which pens were used on a page, so that traced ink keeps its colors.
//!
//! The color of single pixels says little: a camera blurs it, and thin lines
//! mix with the paper. So colors are measured in small blocks, mostly from the
//! darkest pixels, and then grouped into a few pens.

use image::{GrayImage, RgbImage};

/// Side of a block in pixels, about half as wide as a pen line.
const BLOCK: usize = 4;
/// Contrast below which a pixel counts as ink, as in the tracer.
pub const INK: u8 = 128;
const MOST_PENS: usize = 8;

pub struct Pens {
    pub colors: Vec<[u8; 3]>,
    /// Index into `colors` for each pixel that is ink. Others have `NONE`.
    of: Vec<u8>,
}

const NONE: u8 = u8::MAX;

#[derive(Clone, Copy, Default)]
struct Sum {
    rgb: [f32; 3],
    weight: f32,
}

impl Sum {
    fn add(&mut self, other: &Self) {
        for (a, b) in self.rgb.iter_mut().zip(other.rgb) {
            *a += b;
        }
        self.weight += other.weight;
    }

    fn color(&self) -> [f32; 3] {
        self.rgb.map(|c| c / self.weight.max(f32::EPSILON))
    }
}

impl Pens {
    /// Both pictures show the same page in the same size.
    pub fn find(color: &RgbImage, contrast: &GrayImage) -> Self {
        let (w, h) = (contrast.width() as usize, contrast.height() as usize);
        let mut of = vec![NONE; w * h];
        if color.dimensions() != contrast.dimensions() || w == 0 {
            // Never seen, but black ink is better than no file.
            for (o, p) in of.iter_mut().zip(contrast.pixels()) {
                if p.0[0] < INK {
                    *o = 0;
                }
            }
            return Self { colors: vec![[0; 3]], of };
        }
        let (bw, bh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
        let mut sums = vec![Sum::default(); bw * bh];
        for (i, (c, k)) in color.pixels().zip(contrast.pixels()).enumerate() {
            if k.0[0] < INK {
                let [r, g, b] = c.0.map(f32::from);
                let light = (r * 0.299 + g * 0.587 + b * 0.114) / 255.0;
                // The middle of a line shows the ink, its edges the paper.
                let weight = (1.0 - light).max(0.02).powi(3);
                sums[i / w / BLOCK * bw + i % w / BLOCK].add(&Sum { rgb: [r * weight, g * weight, b * weight], weight });
            }
        }
        // The camera's color noise is larger than a block.
        let around = |i: usize| {
            let (x, y) = (i % bw, i / bw);
            let mut sum = Sum::default();
            for ny in y.saturating_sub(1)..=(y + 1).min(bh - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(bw - 1) {
                    sum.add(&sums[ny * bw + nx]);
                }
            }
            sum.color()
        };
        let paper = paper(color, contrast);
        let seen: Vec<Option<[f32; 3]>> = (0..sums.len()).map(|i| (sums[i].weight > 0.0).then(|| around(i))).collect();
        let inks: Vec<([f32; 3], f32)> = seen.iter().zip(&sums).filter_map(|(s, sum)| Some(((*s)?, sum.weight))).collect();
        let pens = group(&inks, paper);
        if pens.is_empty() {
            return Self { colors: Vec::new(), of };
        }
        let nearest = |c: [f32; 3]| {
            let far = |pen: usize| thinned(c, pens[pen], paper).0;
            (0..pens.len()).min_by(|&a, &b| far(a).total_cmp(&far(b))).unwrap_or(0) as u8
        };
        let mut label: Vec<u8> = seen.iter().map(|s| s.map_or(NONE, nearest)).collect();
        for _ in 0..2 {
            label = smooth(&label, &sums, bw, bh);
        }

        // How much lighter than its pen each separate shape is.
        let mut lightness: Vec<Vec<(f32, f32)>> = vec![Vec::new(); pens.len()];
        let mut shapes: Vec<(Vec<usize>, usize, f32)> = Vec::new();
        for part in parts(contrast) {
            let mut votes = [0.0f32; MOST_PENS];
            for &i in &part {
                votes[usize::from(label[i / w / BLOCK * bw + i % w / BLOCK])] += 1.0;
            }
            let best = (0..MOST_PENS).max_by(|&a, &b| votes[a].total_cmp(&votes[b])).unwrap_or(0);
            // Separate shapes have one color. Where pens cross, look closer.
            let rest = part.len() as f32 - votes[best];
            if rest < 150.0 || rest < part.len() as f32 * 0.03 {
                let mut sum = Sum::default();
                for &i in &part {
                    // Counts a block once per pixel, which is a fair weight.
                    sum.add(&sums[i / w / BLOCK * bw + i % w / BLOCK]);
                }
                let light = thinned(sum.color(), pens[best], paper).1;
                lightness[best].push((light, part.len() as f32));
                shapes.push((part, best, light));
            } else {
                for i in part {
                    of[i] = label[i / w / BLOCK * bw + i % w / BLOCK];
                }
            }
        }
        // Pencil next to a black pen, or light blue next to dark blue.
        let mut count = pens.len();
        let splits: Vec<Option<(f32, u8)>> = lightness
            .iter()
            .map(|shapes| {
                let limit = split(shapes)?;
                count += 1;
                Some((limit, count as u8 - 1))
            })
            .collect();
        for (part, pen, light) in shapes {
            let own = match splits[pen] {
                Some((limit, lighter)) if light > limit => lighter,
                _ => pen as u8,
            };
            for i in part {
                of[i] = own;
            }
        }

        // Where two colors meet, the mixture may have looked like a pen.
        let mut place = [NONE; 2 * MOST_PENS];
        let mut used = 0;
        for o in of.iter_mut().filter(|o| **o != NONE) {
            let place = &mut place[usize::from(*o)];
            if *place == NONE {
                *place = used;
                used += 1;
            }
            *o = *place;
        }

        // The darkest half of a pen's ink is the least mixed with paper.
        // Next to another pen it is mixed with that one.
        let alone = |block: usize| {
            let (x, y) = (block % bw, block / bw);
            let near = (y.saturating_sub(2)..=(y + 2).min(bh - 1)).flat_map(|y| (x.saturating_sub(2)..=(x + 2).min(bw - 1)).map(move |x| y * bw + x));
            near.into_iter().all(|n| label[n] == NONE || label[n] == label[block])
        };
        let mut inks: Vec<[Vec<[f32; 3]>; 2]> = vec![Default::default(); usize::from(used)];
        let mut last = usize::MAX;
        for (i, &pen) in of.iter().enumerate().filter(|o| *o.1 != NONE) {
            let block = i / w / BLOCK * bw + i % w / BLOCK;
            if let Some(c) = seen[block].filter(|_| block != last) {
                inks[usize::from(pen)][usize::from(!alone(block))].push(c);
            }
            last = block;
        }
        let colors = inks.into_iter().map(|[alone, mixed]| {
            let mut ink = if alone.is_empty() { mixed } else { alone };
            ink.sort_by(|a, b| a.iter().sum::<f32>().total_cmp(&b.iter().sum()));
            ink.truncate(ink.len().div_ceil(2));
            let n = ink.len().max(1) as f32;
            let sum = ink.iter().fold([0.0; 3], |s, c| [s[0] + c[0], s[1] + c[1], s[2] + c[2]]);
            sum.map(|c| (c / n).round() as u8)
        });
        Self { colors: colors.collect(), of }
    }

    /// The ink of one pen: everything else is white.
    pub fn layer(&self, contrast: &GrayImage, pen: usize) -> GrayImage {
        let mut out = contrast.clone();
        for (p, &o) in out.pixels_mut().zip(&self.of) {
            if usize::from(o) != pen {
                p.0[0] = 255;
            }
        }
        out
    }
}

/// The usual color of the page where nothing is written.
fn paper(color: &RgbImage, contrast: &GrayImage) -> [f32; 3] {
    let mut sum = Sum::default();
    for (c, _) in color.pixels().zip(contrast.pixels()).step_by(7).filter(|(_, k)| k.0[0] == 255) {
        sum.add(&Sum { rgb: c.0.map(f32::from), weight: 1.0 });
    }
    if sum.weight > 0.0 { sum.color() } else { [244.0; 3] }
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// Thin and light lines are ink mixed with paper. Says how far a color is from
/// any such mixture, and the share of paper in the best one.
fn thinned(color: [f32; 3], ink: [f32; 3], paper: [f32; 3]) -> (f32, f32) {
    let way = [0, 1, 2].map(|i| paper[i] - ink[i]);
    let length = way.iter().map(|v| v * v).sum::<f32>().max(1.0);
    let share = (0..3).map(|i| (color[i] - ink[i]) * way[i]).sum::<f32>() / length;
    let share = share.clamp(-0.4, 0.8);
    (distance(color, [0, 1, 2].map(|i| ink[i] + way[i] * share)), share)
}

/// Find the pens as dense places among the colors.
fn group(inks: &[([f32; 3], f32)], paper: [f32; 3]) -> Vec<[f32; 3]> {
    const SIDE: usize = 22;
    let mut cells = vec![Sum::default(); SIDE * SIDE * SIDE];
    for (c, weight) in inks {
        let [r, g, b] = c.map(|v| ((v / 12.0) as usize).min(SIDE - 1));
        cells[(r * SIDE + g) * SIDE + b].add(&Sum { rgb: c.map(|v| v * weight), weight: *weight });
    }
    cells.retain(|c| c.weight > 0.0);
    let all: f32 = cells.iter().map(|c| c.weight).sum();
    let near = |cells: &[Sum], place: [f32; 3], radius: f32| {
        let mut sum = Sum::default();
        cells.iter().filter(|c| distance(c.color(), place) <= radius).for_each(|c| sum.add(c));
        sum
    };
    let mut pens: Vec<[f32; 3]> = Vec::new();
    while pens.len() < MOST_PENS {
        let sums = cells.iter().map(|c| near(&cells, c.color(), 18.0));
        let Some(top) = sums.max_by(|a, b| a.weight.total_cmp(&b.weight)) else { break };
        // Less than that is noise, or where two colors meet.
        if !pens.is_empty() && top.weight < all * 0.01 {
            break;
        }
        let pen = near(&cells, top.color(), 24.0).color();
        cells.retain(|c| distance(c.color(), pen) > 24.0 && thinned(c.color(), pen, paper).0 > 22.0);
        // It may also be the full ink of a pen that was found by its thin lines.
        if let Some(known) = pens.iter_mut().find(|p| thinned(**p, pen, paper).0 < 22.0) {
            *known = pen;
        } else {
            pens.push(pen);
        }
    }
    pens
}

/// Where to divide shapes of one hue into dark and light ones, if they clearly
/// are two kinds. Takes the lightness and size of each.
fn split(shapes: &[(f32, f32)]) -> Option<f32> {
    let mean = |keep: &dyn Fn(f32) -> bool| {
        let (sum, size) = shapes.iter().filter(|s| keep(s.0)).fold((0.0, 0.0), |a, s| (a.0 + s.0 * s.1, a.1 + s.1));
        (sum / size, size)
    };
    let mut limit = mean(&|_| true).0;
    for _ in 0..10 {
        limit = (mean(&|l| l <= limit).0 + mean(&|l| l > limit).0) / 2.0;
    }
    let (dark, light) = (mean(&|l| l <= limit), mean(&|l| l > limit));
    let gap = light.0 - dark.0;
    let all = dark.1 + light.1;
    let between = mean(&|l| (l - limit).abs() < gap / 6.0).1;
    // Comparisons with NaN are false, so a single kind gives nothing.
    (gap > 0.25 && dark.1.min(light.1) > all * 0.03 && between < all * 0.04).then_some(limit)
}

/// Give each block the pen that has most of the ink around it.
fn smooth(label: &[u8], sums: &[Sum], bw: usize, bh: usize) -> Vec<u8> {
    let around = |i: usize| {
        if label[i] == NONE {
            return NONE;
        }
        let (x, y) = (i % bw, i / bw);
        let mut votes = [0.0f32; MOST_PENS];
        for ny in y.saturating_sub(1)..=(y + 1).min(bh - 1) {
            for nx in x.saturating_sub(1)..=(x + 1).min(bw - 1) {
                let n = ny * bw + nx;
                if label[n] != NONE {
                    votes[usize::from(label[n])] += sums[n].weight;
                }
            }
        }
        (0..MOST_PENS).max_by(|&a, &b| votes[a].total_cmp(&votes[b])).unwrap_or(0) as u8
    };
    (0..label.len()).map(around).collect()
}

/// Pixels of ink that touch each other.
fn parts(contrast: &GrayImage) -> Vec<Vec<usize>> {
    let (w, h) = (contrast.width() as usize, contrast.height() as usize);
    let mut open: Vec<bool> = contrast.pixels().map(|p| p.0[0] < INK).collect();
    let mut out = Vec::new();
    for start in 0..open.len() {
        if !std::mem::take(&mut open[start]) {
            continue;
        }
        let mut part = vec![start];
        let mut next = 0;
        while let Some(&i) = part.get(next) {
            next += 1;
            let (x, y) = (i % w, i / w);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    if std::mem::take(&mut open[ny * w + nx]) {
                        part.push(ny * w + nx);
                    }
                }
            }
        }
        out.push(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Luma, Rgb};

    const BLUE: [u8; 3] = [30, 50, 150];
    const RED: [u8; 3] = [190, 30, 40];
    const BLACK: [u8; 3] = [35, 35, 38];

    /// Bars of ink on yellowish paper: x, y, width, height, color.
    fn page(bars: &[(u32, u32, u32, u32, [u8; 3])]) -> (RgbImage, GrayImage) {
        let (mut color, mut contrast) = (RgbImage::from_pixel(400, 300, Rgb([244, 240, 215])), GrayImage::from_pixel(400, 300, Luma([255])));
        for &(x, y, w, h, c) in bars {
            for py in y..y + h {
                for px in x..x + w {
                    // Uneven like a pen, and lighter at the edge.
                    let edge = py == y || py + 1 == y + h;
                    let c = c.map(|v| if edge { v / 2 + 110 } else { v + ((px * 7 + py * 3) % 9) as u8 });
                    color.put_pixel(px, py, Rgb(c));
                    contrast.put_pixel(px, py, Luma([if edge { 90 } else { 0 }]));
                }
            }
        }
        (color, contrast)
    }

    fn pen_at(pens: &Pens, x: usize, y: usize) -> [u8; 3] {
        pens.colors[usize::from(pens.of[y * 400 + x])]
    }

    fn close(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 30)
    }

    #[test]
    fn pens_are_told_apart_even_where_they_touch() {
        // A blue line, a black one, and a red line that crosses the blue one.
        let (color, contrast) = page(&[(20, 40, 300, 8, BLUE), (20, 120, 300, 8, BLACK), (150, 20, 8, 80, RED)]);
        let pens = Pens::find(&color, &contrast);
        assert_eq!(pens.colors.len(), 3, "{:?}", pens.colors);
        assert!(close(pen_at(&pens, 60, 44), BLUE) && close(pen_at(&pens, 280, 44), BLUE), "{:?}", pens.colors);
        assert!(close(pen_at(&pens, 154, 85), RED) && close(pen_at(&pens, 60, 124), BLACK));
        // Together the layers are the whole ink, each part once.
        let ink = |i: &GrayImage| i.pixels().filter(|p| p.0[0] < INK).count();
        let layers: usize = (0..3).map(|p| ink(&pens.layer(&contrast, p))).sum();
        assert_eq!(layers, ink(&contrast));
    }

    #[test]
    fn short_words_on_a_long_line_keep_their_color() {
        let (color, contrast) = page(&[(20, 100, 360, 10, RED), (100, 70, 10, 30, BLUE)]);
        let pens = Pens::find(&color, &contrast);
        assert!(close(pen_at(&pens, 104, 80), BLUE) && close(pen_at(&pens, 200, 104), RED), "{:?}", pens.colors);
    }

    #[test]
    fn pencil_is_not_a_black_pen() {
        let gray = [135, 134, 130];
        let (color, contrast) = page(&[(20, 40, 300, 8, BLACK), (20, 100, 200, 8, gray)]);
        let pens = Pens::find(&color, &contrast);
        assert!(close(pen_at(&pens, 60, 44), BLACK) && close(pen_at(&pens, 60, 104), gray), "{:?}", pens.colors);
    }

    #[test]
    fn one_pen_stays_one_pen() {
        let faded = [68, 83, 162]; // Mixed with a fifth of paper.
        let (color, contrast) = page(&[(20, 40, 300, 8, BLUE), (20, 100, 200, 5, faded)]);
        assert_eq!(Pens::find(&color, &contrast).colors.len(), 1);
        let (color, contrast) = page(&[]);
        assert!(Pens::find(&color, &contrast).colors.is_empty());
    }
}
