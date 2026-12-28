//! Page cleanup in plain Rust: find the page, straighten it, even out the
//! light, find the code box. A page is always the original photo plus four
//! corners, and a shape if it is curved, so every other image can be made again.

use std::io::Cursor;

use image::{
    DynamicImage, GrayImage, ImageDecoder, ImageReader, Limits, Luma, Rgb, RgbImage,
    codecs::jpeg::JpegEncoder, imageops::FilterType,
};
use serde::{Deserialize, Serialize};

use crate::{book::{self, Bend, Cut}, decide::Paper};

/// Longest side of a cleaned page.
const PAGE_SIZE: f32 = 2600.0;

pub type Point = [f32; 2];

/// Page corners in the photo, from 0 to 1: top left, top right, bottom
/// right, bottom left as the page is read. Order therefore includes rotation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Quad(pub [Point; 4]);

impl Quad {
    pub const FULL: Self = Self([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);

    /// Convex, clockwise, inside the photo and not tiny.
    pub fn is_sane(&self) -> bool {
        let p = self.0;
        p.iter().flatten().all(|v| (-0.001..=1.001).contains(v))
            && (0..4).all(|i| cross(p[i], p[(i + 1) % 4], p[(i + 2) % 4]) > 0.001)
    }

    fn touches_border(&self) -> bool {
        self.0.iter().flatten().any(|&v| !(0.005..=0.995).contains(&v))
    }
}

fn cross(a: Point, b: Point, c: Point) -> f32 {
    (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
}

// ---- reading and writing images ----

/// Decode a photo and turn it upright.
pub fn decode(bytes: &[u8]) -> Result<RgbImage, String> {
    if is_heic(bytes) {
        // A new library, so a crash in it must not end more than this photo.
        let image = std::panic::catch_unwind(|| heif_oxide::decode_bytes(bytes)).map_err(|_| "HEIC decoder crashed")?;
        let image = image.map_err(|e| e.to_string())?;
        let rgb = image.to_rgba8().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        return RgbImage::from_raw(image.width as u32, image.height as u32, rgb).ok_or("wrong size".into());
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(orientation);
    Ok(image.into_rgb8())
}

/// Photos of iPhones: a container with the name of its content.
fn is_heic(bytes: &[u8]) -> bool {
    bytes.get(4..8) == Some(b"ftyp") && bytes.get(8..12).is_some_and(|b| matches!(b, b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"mif1" | b"msf1"))
}

/// The format of an upload, if the app can read it.
pub fn mime(bytes: &[u8]) -> Option<&'static str> {
    use image::ImageFormat::*;
    if is_heic(bytes) {
        return std::panic::catch_unwind(|| heif_oxide::read_metadata(bytes).is_ok()).unwrap_or(false).then_some("image/heic");
    }
    if crate::pdf::is_pdf(bytes) {
        return Some("application/pdf");
    }
    match image::guess_format(bytes).ok()? {
        Jpeg => Some("image/jpeg"),
        Png => Some("image/png"),
        WebP => Some("image/webp"),
        _ => None,
    }
}

pub fn jpeg(image: &DynamicImage, quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    image
        .write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality))
        .expect("writing to memory");
    out
}

pub fn thumbnail(image: &RgbImage, size: u32) -> Vec<u8> {
    jpeg(&DynamicImage::ImageRgb8(fit(image, size)), 82)
}

pub(crate) fn fit(image: &RgbImage, size: u32) -> RgbImage {
    let scale = size as f32 / image.width().max(image.height()) as f32;
    if scale >= 1.0 {
        return image.clone();
    }
    let side = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    image::imageops::resize(image, side(image.width()), side(image.height()), FilterType::Triangle)
}

// ---- perspective ----

/// Maps the unit square onto four points.
pub(crate) struct Projection([f32; 8]);

impl Projection {
    pub(crate) fn new(q: &[Point; 4]) -> Self {
        let [a, b, c, d] = *q;
        let (sx, sy) = (a[0] - b[0] + c[0] - d[0], a[1] - b[1] + c[1] - d[1]);
        let (dx1, dy1) = (b[0] - c[0], b[1] - c[1]);
        let (dx2, dy2) = (d[0] - c[0], d[1] - c[1]);
        let det = dx1 * dy2 - dx2 * dy1;
        let g = (sx * dy2 - dx2 * sy) / det;
        let h = (dx1 * sy - sx * dy1) / det;
        Self([
            b[0] - a[0] + g * b[0],
            d[0] - a[0] + h * d[0],
            a[0],
            b[1] - a[1] + g * b[1],
            d[1] - a[1] + h * d[1],
            a[1],
            g,
            h,
        ])
    }

    /// The way back, from the four points onto the unit square.
    pub(crate) fn back(&self) -> Self {
        let [a, b, c, d, e, f, g, h] = self.0;
        let last = a * e - b * d;
        Self([e - f * h, c * h - b, b * f - c * e, f * g - d, a - c * g, c * d - a * f, d * h - e * g, b * g - a * h].map(|v| v / last))
    }

    pub(crate) fn at(&self, u: f32, v: f32) -> Point {
        let m = &self.0;
        let w = m[6] * u + m[7] * v + 1.0;
        [(m[0] * u + m[1] * v + m[2]) / w, (m[3] * u + m[4] * v + m[5]) / w]
    }
}

/// Cut out a page and straighten it. The longest side becomes at most `size`.
pub fn straighten(photo: &RgbImage, quad: &Quad, size: f32) -> RgbImage {
    let (w, h) = (photo.width() as f32, photo.height() as f32);
    let corners = quad.0.map(|[x, y]| [x * w, y * h]);
    let [tl, tr, br, bl] = corners;
    let far = |a: Point, b: Point| (a[0] - b[0]).hypot(a[1] - b[1]);
    let width = far(tl, tr).max(far(bl, br));
    let height = far(tl, bl).max(far(tr, br));
    let scale = (size / width.max(height)).min(1.0);
    // Shrink first when the page is much larger than wanted, to avoid jagged ink.
    if scale < 0.6 {
        let small = fit(photo, (photo.width().max(photo.height()) as f32 * scale) as u32);
        return straighten(&small, quad, size);
    }
    let (out_w, out_h) = ((width * scale).max(8.0) as u32, (height * scale).max(8.0) as u32);
    let map = Projection::new(&corners);
    RgbImage::from_fn(out_w, out_h, |x, y| {
        let [px, py] = map.at(
            (x as f32 + 0.5) / out_w as f32,
            (y as f32 + 0.5) / out_h as f32,
        );
        sample(photo, px - 0.5, py - 0.5)
    })
}

pub(crate) fn sample(image: &RgbImage, x: f32, y: f32) -> Rgb<u8> {
    let x = x.clamp(0.0, image.width() as f32 - 1.0);
    let y = y.clamp(0.0, image.height() as f32 - 1.0);
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(image.width() - 1), (y0 + 1).min(image.height() - 1));
    let (fx, fy) = (x.fract(), y.fract());
    let [a, b, c, d] =
        [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| image.get_pixel(x, y).0);
    Rgb(std::array::from_fn(|i| {
        let top = f32::from(a[i]) * (1.0 - fx) + f32::from(b[i]) * fx;
        let bottom = f32::from(c[i]) * (1.0 - fx) + f32::from(d[i]) * fx;
        (top * (1.0 - fy) + bottom * fy).round() as u8
    }))
}

// ---- finding the page ----

/// Find a page. `None` when its edges aren't clear: using the whole photo is
/// better than a wrong cut.
///
/// Several ways of telling page and table apart each propose an outline. The
/// one whose sides follow real edges in the photo wins.
pub fn find_page(photo: &RgbImage) -> Option<Quad> {
    let small = fit(photo, 640);
    let (w, h) = (small.width() as usize, small.height() as usize);
    // The weakest channel darkens wood and skin, but not paper.
    let gray: Vec<u8> = small.pixels().map(|p| *p.0.iter().min().unwrap()).collect();
    let gray = box_blur(&gray, w, h, 2);

    let mut outlines = Vec::new();
    // Bright paper on a darker table.
    let middle = i32::from(otsu(&gray));
    for step in [0, -40, -20, 20, 40, 60, 80] {
        let Ok(threshold @ 1..) = u8::try_from(middle + step) else { continue };
        let mask: Vec<u8> = gray.iter().map(|&v| u8::from(v > threshold)).collect();
        // Close gaps left by ink and by the shadow at the fold.
        let mask = spread_value(&mask, w, h, 9, true);
        let mask = spread_value(&mask, w, h, 9, false);
        outlines.extend(outline(&mask, w, h, 0.8, 0.0));
    }
    // Paper on a table of the same brightness: only a thin edge, a shadow or a
    // slight color divides them. Even areas are kept apart by it.
    let colors = [0, 1, 2].map(|c| {
        let one: Vec<u8> = small.pixels().map(|p| p.0[c]).collect();
        box_blur(&one, w, h, 1)
    });
    let steps = colors.each_ref().map(|c| {
        let (low, high) = (spread_value(c, w, h, 1, false), spread_value(c, w, h, 1, true));
        high.iter().zip(low).map(|(h, l)| h - l).collect::<Vec<u8>>()
    });
    for limit in [5, 8, 13, 20] {
        let mask: Vec<u8> = (0..w * h).map(|i| u8::from(steps.iter().all(|s| s[i] < limit))).collect();
        outlines.extend(outline(&mask, w, h, 0.45, 2.0));
    }

    let fitted: Vec<_> = outlines.iter().filter_map(|q| fit_sides(&colors, w, h, q)).collect();
    let (_, best) = outlines
        .into_iter()
        .chain(fitted)
        .filter_map(|q| Some((edge_support(&colors, w, h, &q)? + 0.5 * area(&q) / (w * h) as f32, q)))
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let quad = Quad(from_top_left(best).map(|[x, y]| {
        [(x / (w - 1) as f32).clamp(0.0, 1.0), (y / (h - 1) as f32).clamp(0.0, 1.0)]
    }));
    quad.is_sane().then_some(quad)
}

/// Four corners around the largest area of a mask. `filled` is how much of the
/// outline the area must cover, and `grow` moves the corners outwards.
fn outline(mask: &[u8], w: usize, h: usize, filled: f32, grow: f32) -> Option<[Point; 4]> {
    let page = components(mask, w, h).into_iter().max_by_key(|c| c.pixels.len())?;
    let hull = convex_hull(page.pixels.iter().map(|&i| [(i % w) as f32, (i / w) as f32]).collect());
    let size = area(&hull);
    if size < 0.15 * (w * h) as f32 || (page.pixels.len() as f32) < filled * size {
        return None;
    }
    let quad = largest_quad(&hull)?;
    // A page fills its corners. Anything else is not a page, or is covered.
    if area(&quad) < 0.88 * size {
        return None;
    }
    let middle = [0, 1].map(|i| quad.iter().map(|p| p[i]).sum::<f32>() / 4.0);
    let limit = [w as f32 - 1.0, h as f32 - 1.0];
    Some(quad.map(|p| std::array::from_fn(|i| (p[i] + grow * (p[i] - middle[i]).signum()).clamp(0.0, limit[i]))))
}

/// Move each side onto the strongest edge near it and let the sides meet again.
/// This also finds a corner that a finger covers.
fn fit_sides(colors: &[Vec<u8>; 3], w: usize, h: usize, quad: &[Point; 4]) -> Option<[Point; 4]> {
    const REACH: i32 = 24;
    let limit = [w as f32 - 1.0, h as f32 - 1.0];
    let on_border = |a: Point, b: Point| {
        (0..2).any(|i| (a[i] < 3.0 && b[i] < 3.0) || (a[i] > limit[i] - 3.0 && b[i] > limit[i] - 3.0))
    };
    let mut lines = [[[0.0; 2]; 2]; 4];
    for (i, line) in lines.iter_mut().enumerate() {
        let (a, b) = (quad[i], quad[(i + 1) % 4]);
        *line = [a, b];
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        if on_border(a, b) || length < 20.0 {
            continue;
        }
        let out = [(b[1] - a[1]) / length, -(b[0] - a[0]) / length];
        let mut points: Vec<Point> = Vec::new();
        for step in 1..40 {
            let along = step as f32 / 40.0;
            let color = |far: i32| {
                let x = a[0] + (b[0] - a[0]) * along + out[0] * far as f32;
                let y = a[1] + (b[1] - a[1]) * along + out[1] * far as f32;
                let inside = (0.0..w as f32).contains(&x) && (0.0..h as f32).contains(&y);
                inside.then(|| colors.each_ref().map(|c| i32::from(c[y as usize * w + x as usize])))
            };
            let change = |far: i32| {
                let (p, q) = (color(far - 2)?, color(far + 2)?);
                Some(((0..3).map(|c| (p[c] - q[c]).abs()).max()?, far))
            };
            if let Some((strength, far)) = (-REACH..=REACH).filter_map(change).max()
                && strength >= 6
            {
                points.push([along, far as f32]);
            }
        }
        if points.len() < 20 {
            continue;
        }
        // The middle of all slopes ignores the points on a finger.
        let mut slopes: Vec<f32> = Vec::new();
        for (n, p) in points.iter().enumerate() {
            slopes.extend(points[n + 1..].iter().map(|q| (q[1] - p[1]) / (q[0] - p[0])));
        }
        let slope = median(&mut slopes);
        let start = median(&mut points.iter().map(|p| p[1] - slope * p[0]).collect::<Vec<_>>());
        let shift = |p: Point, far: f32| [p[0] + out[0] * far, p[1] + out[1] * far];
        *line = [shift(a, start), shift(b, start + slope)];
    }
    let mut corners = [[0.0; 2]; 4];
    for (i, corner) in corners.iter_mut().enumerate() {
        let meet = crossing(lines[(i + 3) % 4], lines[i])?;
        // Slightly outside is a page cut by the photo's border.
        if (0..2).any(|k| !(-0.03 * limit[k]..=1.03 * limit[k]).contains(&meet[k])) {
            return None;
        }
        *corner = std::array::from_fn(|k| meet[k].clamp(0.0, limit[k]));
    }
    (0..4).all(|i| cross(corners[i], corners[(i + 1) % 4], corners[(i + 2) % 4]) > 0.0).then_some(corners)
}

pub(crate) fn median(values: &mut [f32]) -> f32 {
    let at = values.len() / 2;
    *values.select_nth_unstable_by(at, f32::total_cmp).1
}

fn crossing([a, b]: [Point; 2], [c, d]: [Point; 2]) -> Option<Point> {
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
    let det = u[0] * v[1] - u[1] * v[0];
    if det.abs() < 1e-3 {
        return None;
    }
    let t = ((c[0] - a[0]) * v[1] - (c[1] - a[1]) * v[0]) / det;
    Some([a[0] + t * u[0], a[1] + t * u[1]])
}

/// How well the sides follow edges in the photo, from 0 to 1. `None` when one
/// side doesn't, or when too much of the outline is the photo's own border.
fn edge_support(colors: &[Vec<u8>; 3], w: usize, h: usize, quad: &[Point; 4]) -> Option<f32> {
    let at = |x: f32, y: f32| {
        let inside = (0.0..w as f32).contains(&x) && (0.0..h as f32).contains(&y);
        inside.then(|| colors.each_ref().map(|c| i32::from(c[y as usize * w + x as usize])))
    };
    let (mut sides, mut total) = (0, 0.0);
    for i in 0..4 {
        let (a, b) = (quad[i], quad[(i + 1) % 4]);
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        if length < 20.0 {
            return None;
        }
        // Points inwards, as corners go clockwise.
        let inward = [-(b[1] - a[1]) / length, (b[0] - a[0]) / length];
        let (mut seen, mut edge) = (0, 0);
        for step in 1..40 {
            let along = step as f32 / 40.0;
            let p = [a[0] + (b[0] - a[0]) * along, a[1] + (b[1] - a[1]) * along];
            let look = |far: f32| at(p[0] + inward[0] * far, p[1] + inward[1] * far);
            // Off the photo on the outside: this part of the side is cut.
            let (Some(deep), Some(paper), Some(_)) = (look(11.0), look(5.0), look(-6.0)) else { continue };
            seen += 1;
            // Light that fades across the paper also changes, but evenly. So
            // the step has to be larger than what the paper itself does.
            let table = (-5..=1).filter_map(|far| look(far as f32));
            let step = table.map(|t| (0..3).map(|c| (t[c] - paper[c]).abs()).max().unwrap()).max().unwrap_or(0);
            let fading = (0..3).map(|c| (deep[c] - paper[c]).abs()).max().unwrap();
            edge += usize::from(step >= 6 + 2 * fading.min(20));
        }
        if seen < 8 {
            continue;
        }
        let support = edge as f32 / seen as f32;
        if support < 0.6 {
            return None;
        }
        sides += 1;
        total += support;
    }
    // With fewer sides, it may be anything. Then nothing is cut away.
    (sides >= 2).then(|| total / sides as f32)
}

/// Whether an outline has clearly darker surroundings, as a page on a table
/// has. Pages from a scanner have none, but maybe a drawn frame.
pub fn on_table(photo: &RgbImage, quad: &Quad) -> bool {
    let points = quad.0;
    let inside = |x: f32, y: f32| (0..4).all(|i| cross(points[i], points[(i + 1) % 4], [x, y]) > 0.0);
    let (mut sums, mut counts) = ([0u64; 2], [0u64; 2]);
    for y in 0..100 {
        for x in 0..100 {
            let (fx, fy) = ((x as f32 + 0.5) / 100.0, (y as f32 + 0.5) / 100.0);
            let p = photo.get_pixel((fx * photo.width() as f32) as u32, (fy * photo.height() as f32) as u32);
            let k = usize::from(inside(fx, fy));
            sums[k] += u64::from(luma(p));
            counts[k] += 1;
        }
    }
    let mean = |k: usize| sums[k] as f32 / counts[k].max(1) as f32;
    // A thin strip is a scanner's shadow, not a table.
    counts[0] > 200 && mean(1) - mean(0) > 30.0
}

/// Whether a photo shows a whole page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whole {
    Yes,
    /// The page goes past the photo's border.
    Cut,
    /// No edges were found, so nobody can tell.
    Unclear,
}

impl Whole {
    pub fn of(found: Option<&Quad>) -> Self {
        match found {
            None => Self::Unclear,
            Some(quad) if quad.touches_border() => Self::Cut,
            Some(_) => Self::Yes,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::Cut => "cut",
            Self::Unclear => "unclear",
        }
    }
}

/// Clockwise corners starting at the top left one.
fn from_top_left(mut q: [Point; 4]) -> [Point; 4] {
    let start = (0..4)
        .min_by(|&a, &b| (q[a][0] + q[a][1]).total_cmp(&(q[b][0] + q[b][1])))
        .unwrap();
    q.rotate_left(start);
    q
}

fn area(points: &[Point]) -> f32 {
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f32>().abs() / 2.0
}

/// Clockwise on screen, where y points down.
fn convex_hull(mut points: Vec<Point>) -> Vec<Point> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let half = |points: &mut dyn Iterator<Item = &Point>| {
        let mut out: Vec<Point> = Vec::new();
        for &p in points {
            while out.len() > 1 && cross(out[out.len() - 2], out[out.len() - 1], p) <= 0.0 {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
        out
    };
    let mut hull = half(&mut points.iter());
    hull.extend(half(&mut points.iter().rev()));
    hull
}

fn largest_quad(hull: &[Point]) -> Option<[Point; 4]> {
    // Drop the least important points until trying every choice is cheap.
    let mut p = hull.to_vec();
    while p.len() > 28 {
        let n = p.len();
        let weight = |i: usize| cross(p[(i + n - 1) % n], p[i], p[(i + 1) % n]);
        let least = (0..n).min_by(|&a, &b| weight(a).total_cmp(&weight(b))).unwrap();
        p.remove(least);
    }
    let mut best = (0.0, None);
    for a in 0..p.len() {
        for b in a + 1..p.len() {
            for c in b + 1..p.len() {
                for d in c + 1..p.len() {
                    let quad = [p[a], p[b], p[c], p[d]];
                    let size = area(&quad);
                    if size > best.0 {
                        best = (size, Some(quad));
                    }
                }
            }
        }
    }
    best.1
}

/// Find both pages of an open book, and whether all of it is in the photo if
/// that isn't as for the outline. `None` when it looks like a single page.
pub fn find_spread(photo: &RgbImage, outline: Option<&Quad>) -> Option<([Cut; 2], Option<Whole>)> {
    if let Some((pages, whole)) = book::find(photo) {
        return Some((pages, Some(whole)));
    }
    // A flat book has a shadow in its middle.
    let quad = outline.unwrap_or(&Quad::FULL);
    let fold = upright(photo, quad).1?;
    fold.iter().all(|f| (f - 0.5).abs() < 0.035).then(|| (split_spread(photo, quad).map(Cut::from), None))
}

/// Split an open spread at the fold into its left and right page.
pub fn split_spread(photo: &RgbImage, spread: &Quad) -> [Quad; 2] {
    let (spread, fold) = upright(photo, spread);
    let [above, below] = fold.unwrap_or([0.5; 2]);
    let map = Projection::new(&spread.0);
    let [tl, tr, br, bl] = spread.0;
    let (top, bottom) = (map.at(above, 0.0), map.at(below, 1.0));
    [Quad([tl, top, bottom, bl]), Quad([top, tr, br, bottom])]
}

/// Turn a spread so that its fold runs from top to bottom, and find the fold.
///
/// A phone held flat above a book often doesn't notice that it was turned. The
/// photo then lies on its side.
fn upright(photo: &RgbImage, spread: &Quad) -> (Quad, Option<[f32; 2]>) {
    let [a, b, c, d] = spread.0;
    let flat = straighten(photo, spread, 1000.0);
    let fold = find_fold(&flat);
    if flat.width() >= flat.height() {
        return (*spread, fold.map(|f| f.1));
    }
    // Phones are mostly turned to the left. The top of the book is then on the right.
    let turned = Quad([b, c, d, a]);
    let flat = straighten(photo, &turned, 1000.0);
    let turned_fold = find_fold(&flat);
    // Without an outline the shape is that of the photo and says nothing about the book.
    if *spread == Quad::FULL && turned_fold.map_or(0.0, |f| f.0) <= fold.map_or(0.0, |f| f.0) {
        return (*spread, fold.map(|f| f.1));
    }
    let turned_fold = turned_fold.map(|f| f.1);
    if top_left_filled(&flat) < -0.1 {
        return (Quad([d, a, b, c]), turned_fold.map(|[above, below]| [1.0 - below, 1.0 - above]));
    }
    (turned, turned_fold)
}

/// Pages are written from the top left. Positive when the ink of a spread is
/// nearer to there, negative when it is upside down, near 0 when nobody can tell.
pub(crate) fn top_left_filled(flat: &RgbImage) -> f32 {
    let (w, h) = (flat.width() as usize, flat.height() as usize);
    let gray: Vec<u8> = flat.pixels().map(luma).collect();
    // Closing removes ink, but keeps shadows and fingers.
    let paper = spread_value(&spread_value(&gray, w, h, 8, true), w, h, 8, false);
    let (mut ink, mut sum) = (0u32, 0.0);
    for y in h / 12..h - h / 12 {
        for x in 0..w {
            let across = (x as f32 / w as f32 * 2.0).fract();
            if (0.08..0.92).contains(&across) && f32::from(gray[y * w + x]) < 0.72 * f32::from(paper[y * w + x]) {
                ink += 1;
                sum += 1.0 - across - y as f32 / h as f32;
            }
        }
    }
    if (ink as usize) < w * h / 2000 { 0.0 } else { sum / ink as f32 }
}

/// Where the fold meets the top and the bottom of a straightened spread, and
/// how dark it is.
///
/// The paper bends down at the fold, so it is a soft shadow. Printed margin
/// lines are darker but thin. They only count when there is no shadow.
fn find_fold(flat: &RgbImage) -> Option<(f32, [f32; 2])> {
    const BANDS: usize = 12;
    let (w, h) = (flat.width() as usize, flat.height() as usize);
    if w < 200 || h < 100 {
        return None;
    }
    // Brightness of the paper in each column of a band, ignoring ink.
    let bands: Vec<Vec<u8>> = (0..BANDS)
        .map(|b| {
            let rows = h / 10 + b * h * 8 / 10 / BANDS..h / 10 + (b + 1) * h * 8 / 10 / BANDS;
            (0..w)
                .map(|x| {
                    let mut column: Vec<u8> = rows.clone().map(|y| luma(flat.get_pixel(x as u32, y as u32))).collect();
                    let at = column.len() * 7 / 10;
                    *column.select_nth_unstable(at).1
                })
                .collect()
        })
        .collect();
    let percent = |v: usize| (w * v / 100) as i32;
    let middle = w as i32 / 2;
    // How much darker each column is than the paper on both sides.
    let valley = |bands: &[Vec<u8>], beside: usize| {
        columns(bands, beside + 2, |mean, x| {
            let paper = (mean(x - beside) + mean(x + beside)) / 2.0;
            (paper - mean(x)) / paper.max(1.0)
        })
    };
    // Closing removes lines thinner than this, but no shadow.
    let thin = w / 160;
    let soft: Vec<Vec<u8>> =
        bands.iter().map(|b| spread_value(&spread_value(b, w, 1, thin, true), w, 1, thin, false)).collect();
    let (mut dark, mut fold) = darkest_line(&valley(&soft, w * 4 / 100), middle, percent(12), percent(10));
    if dark < 0.02 {
        (dark, fold) = darkest_line(&valley(&bands, w / 100), middle, percent(4), percent(4));
    }
    // With light from one side, one page fades into the shadow and the other
    // begins bright. The fold is where it jumps, beside the darkest place.
    let near = if dark < 0.02 { middle } else { ((fold[0] + fold[1]) / 2.0 * w as f32) as i32 };
    let step = (w / 160).max(2);
    let jump = |sign: f32| {
        let rise = |mean: &dyn Fn(usize) -> f32, x: usize| (mean(x + step) - mean(x - step)) * sign / mean(x).max(1.0);
        // Light that only fades rises just as much a little further on.
        let jumps = columns(&soft, 3 * step + 2, |mean, x| {
            rise(mean, x) - rise(mean, x - 2 * step).max(rise(mean, x + 2 * step)).max(0.0)
        });
        darkest_line(&jumps, near, percent(5), percent(5))
    };
    let (up, down) = (jump(1.0), jump(-1.0));
    let (best, other) = if up.0 > down.0 { (up, down) } else { (down, up) };
    // An even shadow falls and rises alike.
    if best.0 >= 0.05 && other.0 < 0.5 * best.0 {
        return Some(best);
    }
    (dark >= 0.02).then_some((dark, fold))
}

/// A value for each column of each band, from the brightness around it.
/// 0 where `reach` goes past the picture.
fn columns(bands: &[Vec<u8>], reach: usize, value: impl Fn(&dyn Fn(usize) -> f32, usize) -> f32) -> Vec<Vec<f32>> {
    let one = |band: &Vec<u8>| {
        let mean = |x: usize| band[x - 2..=x + 2].iter().map(|&v| f32::from(v)).sum::<f32>() / 5.0;
        let inside = reach..band.len().saturating_sub(reach);
        // One band must not decide alone.
        (0..band.len()).map(|x| if inside.contains(&x) { value(&mean, x).clamp(-0.2, 0.3) } else { 0.0 }).collect()
    };
    bands.iter().map(one).collect()
}

/// The line from top to bottom with the highest values, no further than `reach`
/// from a column. Returns their mean, and where the line meets top and bottom.
fn darkest_line(values: &[Vec<f32>], middle: i32, reach: i32, lean: i32) -> (f32, [f32; 2]) {
    let w = values[0].len() as f32;
    let mut found = (0.0f32, 0.0f32, [0.5; 2]);
    for at in middle - reach..=middle + reach {
        for lean in (-lean..=lean).step_by(4) {
            let x = |along: f32| at as f32 + lean as f32 * (along - 0.5);
            // The bands leave out a tenth at the top and at the bottom.
            let along = |b: usize| 0.1 + 0.8 * (b as f32 + 0.5) / values.len() as f32;
            let mean = values.iter().enumerate().map(|(b, v)| v[x(along(b)) as usize]).sum::<f32>() / values.len() as f32;
            // Of two that are alike, the one closer to the middle.
            let off = (at - middle).abs() as f32 / w + 0.2 * lean.abs() as f32 / w;
            let score = mean * (1.0 - 2.0 * off);
            if score > found.0 {
                found = (score, mean, [x(0.0) / w, x(1.0) / w]);
            }
        }
    }
    (found.1, found.2)
}

// ---- cleaning ----

pub struct Cleaned {
    pub color: RgbImage,
    /// Dark ink on white, for reading and tracing.
    pub contrast: GrayImage,
}

/// A straightened page in even light, before its edges are trimmed. The code is read here,
/// so trimming can't cut it off.
pub fn page(photo: &RgbImage, quad: &Quad, bend: Option<&Bend>) -> RgbImage {
    match bend {
        Some(bend) => bend.relight(bend.flatten(photo, quad, PAGE_SIZE)),
        None => straighten(photo, quad, PAGE_SIZE),
    }
}

pub fn clean(page: &RgbImage) -> Cleaned {
    let light = Light::measure(page);
    let [x, y, w, h] = light.trimmed(page.width(), page.height());
    let mut color = image::imageops::crop_imm(page, x, y, w, h).to_image();
    let mut contrast = GrayImage::new(w, h);
    for (cx, cy, pixel) in color.enumerate_pixels_mut() {
        let light = light.at(cx + x, cy + y);
        let v = f32::from(luma(pixel)) / light;
        contrast.put_pixel(cx, cy, Luma([(((v - 0.5) / 0.4).clamp(0.0, 1.0) * 255.0) as u8]));
        // The same factor for each channel keeps the ink and paper colors.
        for c in &mut pixel.0 {
            *c = (f32::from(*c) / light * 244.0).min(255.0) as u8;
        }
    }
    Cleaned { color, contrast }
}

fn luma(p: &Rgb<u8>) -> u8 {
    let [r, g, b] = p.0.map(u32::from);
    ((r * 299 + g * 587 + b * 114) / 1000) as u8
}

/// How bright the bare paper is across the page.
struct Light {
    map: Vec<u8>,
    w: usize,
    h: usize,
    scale: f32,
}

impl Light {
    fn measure(page: &RgbImage) -> Self {
        let small = fit(page, 400);
        let (w, h) = (small.width() as usize, small.height() as usize);
        let gray: Vec<u8> = small.pixels().map(luma).collect();
        // Closing removes ink, which is thinner than the radius, but keeps shadows.
        let map = spread_value(&gray, w, h, 7, true);
        let map = spread_value(&map, w, h, 7, false);
        let map = box_blur(&map, w, h, 4);
        Self { map, w, h, scale: small.width() as f32 / page.width() as f32 }
    }

    fn at(&self, x: u32, y: u32) -> f32 {
        let fx = ((x as f32 + 0.5) * self.scale - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = ((y as f32 + 0.5) * self.scale - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let v = |x: usize, y: usize| f32::from(self.map[y * self.w + x]);
        let (tx, ty) = (fx.fract(), fy.fract());
        let top = v(x0, y0) * (1.0 - tx) + v(x1, y0) * tx;
        let bottom = v(x0, y1) * (1.0 - tx) + v(x1, y1) * tx;
        // Very dark areas are not paper. Don't blow them up into noise.
        (top * (1.0 - ty) + bottom * ty).max(40.0)
    }

    /// x, y, width and height without dark strips along the edges, at most 4% each.
    fn trimmed(&self, page_w: u32, page_h: u32) -> [u32; 4] {
        let mut sorted = self.map.clone();
        let middle = sorted.len() / 2;
        let limit = f32::from(*sorted.select_nth_unstable(middle).1) * 0.55;
        let row = |y: usize| self.map[y * self.w..][..self.w].iter().map(|&v| f32::from(v)).sum::<f32>() / self.w as f32;
        let column = |x: usize| (0..self.h).map(|y| f32::from(self.map[y * self.w + x])).sum::<f32>() / self.h as f32;
        let count = |n: usize, dark: &dyn Fn(usize) -> bool| (0..n / 25).take_while(|&i| dark(i)).count();
        let cut = |n: usize| (n as f32 / self.scale) as u32;
        let left = cut(count(self.w, &|i| column(i) < limit));
        let right = cut(count(self.w, &|i| column(self.w - 1 - i) < limit));
        let top = cut(count(self.h, &|i| row(i) < limit));
        let bottom = cut(count(self.h, &|i| row(self.h - 1 - i) < limit));
        [left, top, page_w - left - right, page_h - top - bottom]
    }
}

// ---- code box ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    Left,
    Right,
}

/// Two different crops around a box, so two readings can check each other.
pub struct BoxCrops {
    pub corner: Corner,
    pub tight: Vec<u8>,
    pub wide: Vec<u8>,
}

/// Find hand-drawn boxes in the given top corners of an untrimmed page.
pub fn find_boxes(page: &RgbImage, corners: &[Corner]) -> Vec<BoxCrops> {
    let small = fit(page, 1400);
    let scale = page.width() as f32 / small.width() as f32;
    let (w, h) = (small.width() as usize, small.height() as usize);
    let light = Light::measure(&small);
    // Codes sit at the very top. Lower down, joined-up words can look like boxes.
    let band = h * 15 / 100;
    let ink: Vec<u8> = (0..band * w)
        .map(|i| {
            let (x, y) = ((i % w) as u32, (i / w) as u32);
            u8::from(f32::from(luma(small.get_pixel(x, y))) / light.at(x, y) < 0.68)
        })
        .collect();
    // Join small gaps in the pen line.
    let ink = spread_value(&ink, w, band, 1, true);
    let mut found: Vec<(f32, Corner, [usize; 4])> = Vec::new();
    for part in components(&ink, w, band) {
        let [x0, y0, x1, y1] = part.bounds;
        let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        let corner = if x0 + x1 < w { Corner::Left } else { Corner::Right };
        let fits = (0.05..0.45).contains(&(bw / w as f32))
            && (0.012..0.1).contains(&(bh / h as f32))
            && (1.2..8.0).contains(&(bw / bh));
        if !fits || !corners.contains(&corner) {
            continue;
        }
        let sides = part.side_coverage(w);
        if sides < 0.8 {
            continue;
        }
        let outer = if corner == Corner::Left { x0 } else { w - 1 - x1 };
        found.push(((outer + y0) as f32, corner, part.bounds));
    }
    // The outermost box in each corner is the code.
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let crop = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let x = (x0 * scale).max(0.0) as u32;
        let y = (y0 * scale).max(0.0) as u32;
        let right = ((x1 * scale) as u32).min(page.width());
        let bottom = ((y1 * scale) as u32).min(page.height());
        image::imageops::crop_imm(page, x, y, right - x, bottom - y).to_image()
    };
    let mut out: Vec<BoxCrops> = Vec::new();
    for (_, corner, [x0, y0, x1, y1]) in found {
        if out.iter().any(|b| b.corner == corner) {
            continue;
        }
        let [x0, y0, x1, y1] = [x0, y0, x1, y1].map(|v| v as f32);
        let bh = y1 - y0;
        let tight = clean(&crop(x0 - bh * 0.15, y0 - bh * 0.15, x1 + bh * 0.15, y1 + bh * 0.15));
        let wide = crop(x0 - bh * 0.7, y0 - bh * 0.6, x1 + bh * 0.7, y1 + bh * 0.6);
        out.push(BoxCrops {
            corner,
            tight: enlarged(DynamicImage::ImageLuma8(tight.contrast), 420),
            wide: enlarged(DynamicImage::ImageRgb8(wide), 640),
        });
    }
    out
}

/// The top strip of a page, for codes written without a box.
pub fn top_strip(page: &RgbImage) -> Vec<u8> {
    let strip = image::imageops::crop_imm(page, 0, 0, page.width(), page.height() / 9).to_image();
    enlarged(DynamicImage::ImageRgb8(strip), 1280)
}

fn enlarged(image: DynamicImage, width: u32) -> Vec<u8> {
    let height = (image.height() * width / image.width().max(1)).max(1);
    jpeg(&image.resize_exact(width, height, FilterType::CatmullRom), 92)
}

pub(crate) struct Component {
    pub(crate) pixels: Vec<usize>,
    pub(crate) bounds: [usize; 4],
}

impl Component {
    /// How much of its weakest side a drawn rectangle covers.
    fn side_coverage(&self, w: usize) -> f32 {
        let [x0, y0, x1, y1] = self.bounds;
        let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
        // Hand-drawn boxes lean and bulge.
        let slack = (bh / 5).max(3);
        let mut rows = [vec![false; bw], vec![false; bw]];
        let mut columns = [vec![false; bh], vec![false; bh]];
        for &i in &self.pixels {
            let (x, y) = (i % w, i / w);
            if y - y0 < slack {
                rows[0][x - x0] = true;
            }
            if y1 - y < slack {
                rows[1][x - x0] = true;
            }
            if x - x0 < slack {
                columns[0][y - y0] = true;
            }
            if x1 - x < slack {
                columns[1][y - y0] = true;
            }
        }
        let share = |v: &Vec<bool>| v.iter().filter(|&&b| b).count() as f32 / v.len() as f32;
        rows.iter().chain(&columns).map(share).fold(1.0, f32::min)
    }
}

pub(crate) fn components(mask: &[u8], w: usize, h: usize) -> Vec<Component> {
    let mut seen = vec![false; mask.len()];
    let mut out = Vec::new();
    for start in 0..mask.len() {
        if mask[start] == 0 || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut pixels = vec![start];
        let mut bounds = [w, h, 0, 0];
        let mut next = 0;
        while let Some(&i) = pixels.get(next) {
            next += 1;
            let (x, y) = (i % w, i / w);
            bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let n = ny * w + nx;
                    if mask[n] != 0 && !seen[n] {
                        seen[n] = true;
                        pixels.push(n);
                    }
                }
            }
        }
        out.push(Component { pixels, bounds });
    }
    out
}

// ---- paper look ----

/// What can be measured about the paper itself.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct PaperLook {
    /// Width / height, when all four corners were visible.
    pub aspect: Option<f32>,
    /// Distance between lines, as a share of the page height.
    pub ruling: Option<f32>,
}

pub fn paper_look(page: &RgbImage, quad: &Quad, found: bool) -> PaperLook {
    PaperLook {
        aspect: (found && !quad.touches_border())
            .then(|| page.width() as f32 / page.height() as f32),
        ruling: ruling(page),
    }
}

/// Compare a page with a notebook. Only clear differences count.
pub fn compare_paper(a: &PaperLook, b: &PaperLook) -> Paper {
    let ratio = |a: f32, b: f32| (a / b).max(b / a);
    if let (Some(a), Some(b)) = (a.aspect, b.aspect)
        && ratio(a, b) > 1.18
    {
        return Paper::Disagrees;
    }
    match (a.ruling, b.ruling) {
        (Some(a), Some(b)) => match ratio(a, b) {
            r if r < 1.05 => Paper::Agrees,
            // Writing on every second line can double the measured distance.
            r if r < 1.12 || (r / r.round() - 1.0).abs() < 0.06 && r > 1.5 => Paper::Unknown,
            _ => Paper::Disagrees,
        },
        _ => Paper::Unknown,
    }
}

/// Look for evenly spaced rows of printed lines or dots.
fn ruling(page: &RgbImage) -> Option<f32> {
    const H: usize = 1200;
    let w = (page.width() as usize * H / page.height() as usize).max(8);
    let small = image::imageops::resize(page, w as u32, H as u32, FilterType::Triangle);
    let light = Light::measure(&small);
    // Middle of the page, away from the fold and edges. The median over strips
    // keeps lines that cross the page and drops most handwriting.
    const STRIPS: usize = 12;
    let (from, to) = (w / 10, w - w / 10);
    let strip = ((to - from) / STRIPS).max(1);
    let rows: Vec<f32> = (H / 10..H - H / 20)
        .map(|y| {
            let mut dark: Vec<f32> = (0..STRIPS)
                .map(|s| {
                    let start = from + s * strip;
                    (start..start + strip)
                        .map(|x| 1.0 - f32::from(luma(small.get_pixel(x as u32, y as u32))) / light.at(x as u32, y as u32))
                        .sum::<f32>()
                        / strip as f32
                })
                .collect();
            *dark.select_nth_unstable_by(STRIPS / 2, f32::total_cmp).1
        })
        .collect();
    let n = rows.len();
    let flat: Vec<f32> = (0..n)
        .map(|i| {
            let near = &rows[i.saturating_sub(20)..(i + 21).min(n)];
            rows[i] - near.iter().sum::<f32>() / near.len() as f32
        })
        .collect();
    let energy = flat.iter().map(|v| v * v).sum::<f32>() / n as f32;
    if energy.sqrt() < 0.002 {
        return None;
    }
    let score: Vec<f32> = (0..=100)
        .map(|lag| flat.iter().zip(&flat[lag..]).map(|(a, b)| a * b).sum::<f32>() / (n - lag) as f32 / energy)
        .collect();
    let peak = |l: usize| score[l] > score[l - 1] && score[l] >= score[l + 1];
    let best = (14..100).filter(|&l| peak(l)).max_by(|&a, &b| score[a].total_cmp(&score[b]))?;
    if score[best] < 0.35 {
        return None;
    }
    // Multiples of the true distance score almost as well. Take the smallest.
    let first = (14..=best).find(|&l| peak(l) && score[l] > score[best] * 0.8)?;
    // Finer than one row: fit a parabola through the peak.
    let (a, b, c) = (score[first - 1], score[first], score[first + 1]);
    Some((first as f32 + (a - c) / (2.0 * (a - 2.0 * b + c))) / H as f32)
}

// ---- comparing two photos of a page ----

/// 0 to 1: how alike the ink of two contrast images is.
///
/// Different pages of one notebook share lines and layout, so whole pages
/// always look related. Small blocks only match when the words are the same.
/// Each block may shift a little, since two photos never line up exactly.
pub fn similarity(a: &GrayImage, b: &GrayImage) -> f32 {
    const W: i32 = 192;
    const H: i32 = 256;
    const BLOCK: i32 = 32;
    const SHIFT: i32 = 6;
    let grid = |image: &GrayImage| -> Vec<f32> {
        let small = image::imageops::resize(image, W as u32, H as u32, FilterType::Triangle);
        let ink: Vec<u8> = small.pixels().map(|p| 255 - p.0[0]).collect();
        box_blur(&ink, W as usize, H as usize, 1).into_iter().map(f32::from).collect()
    };
    let (a, b) = (grid(a), grid(b));
    let compare = |x0: i32, y0: i32, dx: i32, dy: i32| {
        let n = (BLOCK * BLOCK) as f32;
        let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for y in y0..y0 + BLOCK {
            for x in x0..x0 + BLOCK {
                let p = a[(y * W + x) as usize];
                let (bx, by) = (x + dx, y + dy);
                let inside = (0..W).contains(&bx) && (0..H).contains(&by);
                let q = if inside { b[(by * W + bx) as usize] } else { 0.0 };
                sa += p;
                sb += q;
                saa += p * p;
                sbb += q * q;
                sab += p * q;
            }
        }
        let (va, vb) = (saa - sa * sa / n, sbb - sb * sb / n);
        (va, (sab - sa * sb / n) / (va * vb).sqrt().max(1.0))
    };
    let (mut total, mut weight) = (0.0, 0.0);
    for y in (0..H).step_by(BLOCK as usize) {
        for x in (0..W).step_by(BLOCK as usize) {
            let mut best = (0.0, 0.0f32);
            for dy in -SHIFT..=SHIFT {
                for dx in -SHIFT..=SHIFT {
                    let (ink, score) = compare(x, y, dx, dy);
                    best = (ink, best.1.max(score));
                }
            }
            // Blocks with more ink say more. Empty ones say nothing.
            total += best.0.sqrt() * best.1;
            weight += best.0.sqrt();
        }
    }
    if weight < 1.0 { 0.0 } else { total / weight }
}

// ---- helpers on plain gray buffers ----

/// Maximum (`grow`) or minimum over a square window.
pub(crate) fn spread_value(data: &[u8], w: usize, h: usize, radius: usize, grow: bool) -> Vec<u8> {
    let pick = |values: &mut dyn Iterator<Item = u8>| {
        if grow { values.max() } else { values.min() }.unwrap()
    };
    let mut across = vec![0; data.len()];
    for y in 0..h {
        let row = &data[y * w..][..w];
        for x in 0..w {
            let window = &row[x.saturating_sub(radius)..(x + radius + 1).min(w)];
            across[y * w + x] = pick(&mut window.iter().copied());
        }
    }
    let mut out = vec![0; data.len()];
    for y in 0..h {
        for x in 0..w {
            let rows = y.saturating_sub(radius)..(y + radius + 1).min(h);
            out[y * w + x] = pick(&mut rows.map(|y| across[y * w + x]));
        }
    }
    out
}

pub(crate) fn box_blur(data: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
    let mean = |values: &mut dyn Iterator<Item = u8>| {
        let (sum, n) = values.fold((0u32, 0u32), |(s, n), v| (s + u32::from(v), n + 1));
        (sum / n) as u8
    };
    let mut across = vec![0; data.len()];
    for y in 0..h {
        for x in 0..w {
            let window = &data[y * w + x.saturating_sub(radius)..y * w + (x + radius + 1).min(w)];
            across[y * w + x] = mean(&mut window.iter().copied());
        }
    }
    let mut out = vec![0; data.len()];
    for y in 0..h {
        for x in 0..w {
            let rows = y.saturating_sub(radius)..(y + radius + 1).min(h);
            out[y * w + x] = mean(&mut rows.map(|y| across[y * w + x]));
        }
    }
    out
}

/// The brightness that best separates two groups.
pub(crate) fn otsu(data: &[u8]) -> u8 {
    let mut histogram = [0f64; 256];
    for &v in data {
        histogram[v as usize] += 1.0;
    }
    let total = data.len() as f64;
    let sum: f64 = histogram.iter().enumerate().map(|(v, n)| v as f64 * n).sum();
    let (mut below, mut below_sum, mut best) = (0.0, 0.0, (0.0, 0));
    for (v, n) in histogram.iter().enumerate() {
        below += n;
        below_sum += v as f64 * n;
        let above = total - below;
        if below == 0.0 || above == 0.0 {
            continue;
        }
        let gap = below_sum / below - (sum - below_sum) / above;
        let score = below * above * gap * gap;
        if score > best.0 {
            best = (score, v as u8);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ruled page seen at an angle on a dark desk.
    fn photo(corners: [Point; 4], line_every: f32) -> RgbImage {
        let mut image = RgbImage::from_pixel(1200, 1600, Rgb([70, 50, 35]));
        let map = Projection::new(&corners.map(|[x, y]| [x * 1200.0, y * 1600.0]));
        for v in 0..4000 {
            for u in 0..3000 {
                let (u, v) = (u as f32 / 3000.0, v as f32 / 4000.0);
                let line = (v % line_every) < 0.0025;
                // A box in the top right corner.
                let (bx, by) = ((u - 0.7) / 0.25, (v - 0.03) / 0.045);
                let inside = (0.0..1.0).contains(&bx) && (0.0..1.0).contains(&by);
                let edge = bx < 0.03 || bx > 0.97 || by < 0.09 || by > 0.91;
                let light = 0.75 + 0.25 * u;
                let value = if inside && edge { 40.0 } else if line { 170.0 } else { 235.0 };
                let [x, y] = map.at(u, v);
                image.put_pixel(x as u32, y as u32, Rgb([(value * light) as u8; 3]));
            }
        }
        image
    }

    const CORNERS: [Point; 4] = [[0.12, 0.1], [0.86, 0.14], [0.9, 0.9], [0.08, 0.88]];

    #[test]
    fn finds_the_page_and_measures_it() {
        let photo = photo(CORNERS, 0.03);
        let quad = find_page(&photo).expect("page");
        for (found, real) in quad.0.iter().zip(CORNERS) {
            assert!((found[0] - real[0]).abs() < 0.02 && (found[1] - real[1]).abs() < 0.02, "{quad:?}");
        }
        let page = page(&photo, &quad, None);
        let look = paper_look(&page, &quad, true);
        assert!((look.ruling.unwrap() - 0.03).abs() < 0.001, "{look:?}");
        assert!(look.aspect.is_some());

        let boxes = find_boxes(&page, &[Corner::Left, Corner::Right]);
        assert_eq!(boxes.len(), 1);
        assert_eq!(boxes[0].corner, Corner::Right);
        assert!(find_boxes(&page, &[Corner::Left]).is_empty());

        // Even light: bare paper is white everywhere.
        let cleaned = clean(&page);
        let (w, h) = cleaned.contrast.dimensions();
        for x in [w / 10, w * 9 / 10] {
            assert!((0..h).filter(|&y| cleaned.contrast.get_pixel(x, y).0[0] > 240).count() > h as usize * 2 / 3);
        }
    }

    #[test]
    fn keeps_the_whole_photo_when_no_page_stands_out() {
        let blank = RgbImage::from_pixel(800, 600, Rgb([230, 230, 228]));
        assert_eq!(find_page(&blank), None);
        assert_eq!(ruling(&blank), None);
    }

    #[test]
    fn splits_at_the_fold_not_in_the_middle() {
        let spread = RgbImage::from_fn(1000, 700, |x, _| {
            let shade = 60.0 * (-(x as f32 - 540.0).powi(2) / 400.0).exp();
            Rgb([(230.0 - shade) as u8; 3])
        });
        let [left, right] = split_spread(&spread, &Quad::FULL);
        assert!((left.0[1][0] - 0.54).abs() < 0.01, "{left:?}");
        assert_eq!(left.0[1], right.0[0]);
        assert!(left.is_sane() && right.is_sane());
    }

    #[test]
    fn paper_comparison_only_trusts_clear_differences() {
        let look = |aspect, ruling| PaperLook { aspect, ruling };
        let lined = look(Some(0.7), Some(0.03));
        assert_eq!(compare_paper(&lined, &look(Some(0.72), Some(0.0305))), Paper::Agrees);
        assert_eq!(compare_paper(&lined, &look(None, Some(0.038))), Paper::Disagrees);
        assert_eq!(compare_paper(&lined, &look(Some(1.0), None)), Paper::Disagrees);
        assert_eq!(compare_paper(&lined, &look(None, Some(0.06))), Paper::Unknown);
        assert_eq!(compare_paper(&lined, &look(Some(0.7), None)), Paper::Unknown);
    }

    #[test]
    fn insane_corners_are_refused() {
        assert!(Quad::FULL.is_sane());
        let Quad([a, b, c, d]) = Quad::FULL;
        assert!(Quad([b, c, d, a]).is_sane(), "rotated");
        assert!(!Quad([b, a, d, c]).is_sane(), "mirrored");
        assert!(!Quad([a, c, b, d]).is_sane(), "crossed");
        assert!(!Quad([a, b, c, [f32::NAN, 1.0]]).is_sane());
    }

    #[test]
    fn a_cut_page_is_noticed() {
        let whole = photo([[0.1, 0.1], [0.9, 0.12], [0.88, 0.9], [0.12, 0.88]], 0.04);
        assert_eq!(Whole::of(find_page(&whole).as_ref()), Whole::Yes);
        // Move the camera, so that the left side is missing.
        let cut = image::imageops::crop_imm(&whole, 300, 0, 900, 1600).to_image();
        assert_eq!(Whole::of(find_page(&cut).as_ref()), Whole::Cut);
        // Only paper.
        let close = image::imageops::crop_imm(&whole, 250, 300, 700, 1000).to_image();
        assert_eq!(Whole::of(find_page(&close).as_ref()), Whole::Unclear);
    }

    #[test]
    fn a_corner_under_a_finger_is_worked_out() {
        let corners = [[0.1, 0.1], [0.9, 0.12], [0.88, 0.9], [0.12, 0.88]];
        let mut image = photo(corners, 0.04);
        for (x, y, p) in image.enumerate_pixels_mut() {
            let (dx, dy) = ((x as f32 - 1150.0) / 200.0, (y as f32 - 1440.0) / 60.0);
            if dx * dx + dy * dy < 1.0 {
                *p = Rgb([190, 140, 115]);
            }
        }
        let found = find_page(&image).unwrap();
        for (a, b) in found.0.iter().zip(corners) {
            assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 0.015, "{found:?}");
        }
    }
}
