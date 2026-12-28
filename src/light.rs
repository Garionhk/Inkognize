//! Even light on a page whose shape in space is known.
//!
//! Paper that turns away from the lamp is darker, and little light gets into
//! the fold. How a page is lit is mostly told by its slopes, so a few numbers
//! describe it, and a picture or a finger can't be mistaken for a shadow. What
//! is left, like the shadow of a hand, is only taken away where the paper has
//! its usual color.

use image::RgbImage;

use crate::{
    book::solve,
    imaging::{self, Point},
};

/// Longest side of the picture in which light is measured.
const SIZE: u32 = 320;
/// Things that light may depend on.
const TERMS: usize = 11;
/// Darker parts than this would show more noise than writing.
const MOST: f32 = 3.5;

/// Take away shadows. `slope` tells for a place on the page, from 0 to 1, how
/// far the paper there is turned sideways and up or down.
pub fn even(page: &RgbImage, slope: impl Fn(Point) -> Point) -> RgbImage {
    let small = imaging::fit(page, SIZE);
    let (w, h) = (small.width() as usize, small.height() as usize);
    // Without ink, which is thinner than that.
    let paper: [Vec<f32>; 3] = std::array::from_fn(|c| {
        let one: Vec<u8> = small.pixels().map(|p| p.0[c]).collect();
        let one = imaging::spread_value(&imaging::spread_value(&one, w, h, 4, true), w, h, 4, false);
        one.into_iter().map(|v| f32::from(v.max(4)).ln()).collect()
    });
    let at = |i: usize| [((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32];
    let terms: Vec<[f64; TERMS]> = (0..w * h)
        .map(|i| {
            let [u, v] = at(i);
            let [x, y] = slope([u, v]);
            let deep = |from: f32| (-from / 0.05).exp();
            [1.0, x, y, x * x, y * y, x * y, u - 0.5, v - 0.5, (u - 0.5) * (v - 0.5), deep(u), deep(1.0 - u)].map(f64::from)
        })
        .collect();
    let Some(models) = fit(&terms, &paper) else { return page.clone() };
    let lit = |i: usize, c: usize| terms[i].iter().zip(&models[c]).map(|(a, b)| a * b).sum::<f64>() as f32;

    // What the slopes don't explain, if it is a shadow: about as much darker
    // in each color. Skin, pictures and the table aren't.
    let mut rest = vec![[0.0f32; 3]; w * h];
    let mut known = vec![0.0f32; w * h];
    for i in 0..w * h {
        let off: [f32; 3] = std::array::from_fn(|c| paper[c][i] - lit(i, c));
        let mean = off.iter().sum::<f32>() / 3.0;
        let tint = off.iter().map(|v| (v - mean).abs()).fold(0.0, f32::max);
        known[i] = (1.0 - (tint - 0.08) / 0.08).clamp(0.0, 1.0) * (1.0 - (-mean - 0.9) / 0.4).clamp(0.0, 1.0);
        rest[i] = off;
    }
    let rest = filled(&rest, &known, w, h);

    // The light of the brightest paper, so that its color stays.
    let light: Vec<[f32; 3]> = (0..w * h).map(|i| std::array::from_fn(|c| lit(i, c) + rest[i][c])).collect();
    let full: [f32; 3] = std::array::from_fn(|c| {
        let mut all: Vec<f32> = light.iter().map(|l| l[c]).collect();
        let at = all.len() * 85 / 100;
        *all.select_nth_unstable_by(at, f32::total_cmp).1
    });
    let gain: Vec<[f32; 3]> = light.iter().map(|l| std::array::from_fn(|c| (full[c] - l[c]).clamp(-0.4, MOST.ln()).exp())).collect();
    let (fx, fy) = (w as f32 / page.width() as f32, h as f32 / page.height() as f32);
    let mut out = page.clone();
    for (x, y, pixel) in out.enumerate_pixels_mut() {
        let (gx, gy) = (((x as f32 + 0.5) * fx - 0.5).clamp(0.0, w as f32 - 1.0), ((y as f32 + 0.5) * fy - 0.5).clamp(0.0, h as f32 - 1.0));
        let (i, j) = ((gx as usize).min(w.saturating_sub(2)), (gy as usize).min(h.saturating_sub(2)));
        let (a, b) = (gx - i as f32, gy - j as f32);
        let near = |i: usize, j: usize| &gain[j.min(h - 1) * w + i.min(w - 1)];
        for (c, v) in pixel.0.iter_mut().enumerate() {
            let row = |j: usize| near(i, j)[c] * (1.0 - a) + near(i + 1, j)[c] * a;
            *v = (f32::from(*v) * (row(j) * (1.0 - b) + row(j + 1) * b)).round().min(255.0) as u8;
        }
    }
    out
}

/// The light on bare paper for each color, as a logarithm. The same places are
/// trusted for all of them.
fn fit(terms: &[[f64; TERMS]], paper: &[Vec<f32>; 3]) -> Option<[[f64; TERMS]; 3]> {
    let mut trust = vec![1.0f64; terms.len()];
    let mut found = [[0.0; TERMS]; 3];
    for round in 0..12 {
        let mut left = vec![[0.0; TERMS]; TERMS];
        let mut right = [[0.0; TERMS]; 3];
        for (i, t) in terms.iter().enumerate() {
            for a in 0..TERMS {
                let weight = trust[i] * t[a];
                (0..=a).for_each(|b| left[a][b] += weight * t[b]);
                (0..3).for_each(|c| right[c][a] += weight * f64::from(paper[c][i]));
            }
        }
        for a in 0..TERMS {
            // Without a reason there is no difference in light.
            left[a][a] += if a == 0 { 1e-6 } else { 0.004 * terms.len() as f64 };
        }
        let left: [[f64; TERMS]; TERMS] = std::array::from_fn(|a| std::array::from_fn(|b| left[a.max(b)][a.min(b)]));
        for c in 0..3 {
            found[c] = solve(left.to_vec(), right[c])?;
        }
        let limit = (0.5 * 0.75f64.powi(round)).max(0.05);
        for (i, t) in terms.iter().enumerate() {
            let off = (0..3).map(|c| f64::from(paper[c][i]) - t.iter().zip(&found[c]).map(|(a, b)| a * b).sum::<f64>());
            // Nothing is brighter than lit paper, but much is darker.
            let worst = off.map(|v| if v > 0.0 { v * 0.6 } else { -v }).fold(0.0, f64::max);
            trust[i] = 1.0 / (1.0 + (worst / limit).powi(2));
        }
    }
    Some(found)
}

/// Smooth values that are carried on from where they are known.
fn filled(values: &[[f32; 3]], known: &[f32], w: usize, h: usize) -> Vec<[f32; 3]> {
    let blur = |data: &[f32], radius: usize| {
        let pass = |data: &[f32], n: usize, lines: usize, step: usize, next: usize| {
            let mut out = vec![0.0; data.len()];
            for line in 0..lines {
                let at = |i: usize| line * next + i * step;
                let mut sum: f32 = (0..radius.min(n)).map(|i| data[at(i)]).sum();
                for i in 0..n {
                    sum += if i + radius < n { data[at(i + radius)] } else { 0.0 };
                    sum -= if i > radius { data[at(i - radius - 1)] } else { 0.0 };
                    out[at(i)] = sum / (2 * radius + 1) as f32;
                }
            }
            out
        };
        pass(&pass(data, w, h, 1, w), h, w, w, 1)
    };
    let mut out = vec![[0.0f32; 3]; values.len()];
    // First what is known around the place, and further away only if nothing is.
    for radius in [40, 12, 2] {
        let weight = blur(known, radius);
        let sums: [Vec<f32>; 3] = std::array::from_fn(|c| blur(&values.iter().zip(known).map(|(v, k)| v[c] * k).collect::<Vec<_>>(), radius));
        for (i, out) in out.iter_mut().enumerate() {
            let sure = (weight[i] * 2.0).min(1.0);
            for c in 0..3 {
                out[c] = out[c] * (1.0 - sure) + sums[c][i] / weight[i].max(1e-3) * sure;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    /// The page turns away towards the fold at its left side.
    fn slope([u, _]: Point) -> Point {
        [-0.9 * (-u / 0.15).exp(), 0.0]
    }

    #[test]
    fn dark_parts_get_the_light_of_the_others() {
        let paper = [230.0, 215.0, 185.0];
        let page = RgbImage::from_fn(700, 1000, |x, y| {
            let [u, v] = [x as f32 / 700.0, y as f32 / 1000.0];
            // Browner where it is darker, and a hand's shadow over a corner.
            let lit = 1.0 + 0.7 * slope([u, v])[0];
            let hand = if u + v > 1.5 { 0.7 } else { 1.0 };
            let ink = if y % 25 < 4 && x % 9 < 6 { 0.3 } else { 1.0 };
            let picture = (300..450).contains(&x) && (300..450).contains(&y);
            let color = if picture { [60.0, 90.0, 190.0] } else { paper.map(|p| p * ink) };
            Rgb([0, 1, 2].map(|c| (color[c] * lit.powf(1.0 + 0.2 * c as f32) * hand) as u8))
        });
        let even = even(&page, slope);
        // Between the lines of print.
        let at = |x: u32, y: u32| even.get_pixel(x, y).0;
        for (x, y) in [(15, 515), (60, 115), (200, 715), (500, 215), (660, 965)] {
            let off = at(x, y).iter().zip(paper).map(|(&v, p)| (f32::from(v) - p).abs()).fold(0.0, f32::max);
            assert!(off < 28.0, "{x} {y}: {:?} was {:?}", at(x, y), page.get_pixel(x, y).0);
        }
        let [r, _, b] = at(375, 380);
        assert!(b > r + 90 && r < 100, "a picture is no shadow: {:?}", at(375, 380));
        assert!(at(200, 727)[0] < 110, "ink stays dark: {:?}", at(200, 727));
    }
}
