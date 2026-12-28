//! What on a page is ink, and what is a printed picture.
//!
//! The high-contrast picture of a page has one threshold for the whole page.
//! That is good for reading, but a tracer then breaks up faint print and turns
//! photos into blots. Here the threshold follows the ink around each place.

use image::{GrayImage, Luma, RgbImage, imageops::FilterType};

use crate::{
    imaging::{box_blur, components, fit, median, spread_value},
    ink::INK,
};

pub struct Drawing {
    /// Ink is dark on white. Pictures and what is no part of the page are left out.
    pub ink: GrayImage,
    /// Left, top, right and bottom of each picture.
    pub pictures: Vec<[u32; 4]>,
}

/// Size of the small copy in which pictures and fingers are found.
const SMALL: u32 = 400;
/// The ink's own darkness is measured in blocks of this size.
const BLOCK: u32 = 4;

impl Drawing {
    /// Takes a page after `imaging::clean`.
    pub fn find(color: &RgbImage) -> Self {
        let mut ink = darkness(color);
        let (w, h) = ink.dimensions();
        let (pictures, foreign, small) = solid(color);
        for &[left, top, right, bottom] in &pictures {
            for y in top..bottom {
                for x in left..right {
                    ink.put_pixel(x, y, Luma([255]));
                }
            }
        }
        let mask: Vec<u8> = ink.pixels().map(|p| u8::from(p.0[0] < INK)).collect();
        let margin = (w / 60) as usize;
        let (w, h) = (w as usize, h as usize);
        let (sw, sh) = (small.0 as usize, small.1 as usize);
        for part in components(&mask, w, h) {
            let [x0, y0, x1, y1] = part.bounds;
            // Shadows of the page's edge, and what is seen next to it.
            let outside = x1 < margin || y1 < margin || x0 + margin >= w || y0 + margin >= h;
            let touches = x0 == 0 || y0 == 0 || x1 + 1 == w || y1 + 1 == h;
            let along = touches && (x1 - x0).max(y1 - y0) > h / 10;
            // Counted, because a finger may touch the end of a line.
            let covered = || part.pixels.iter().filter(|&&i| foreign[(i / w * sh / h) * sw + i % w * sw / w] != 0).count() * 2 > part.pixels.len();
            if part.pixels.len() < 8 || outside || along || covered() {
                for i in part.pixels {
                    ink.put_pixel((i % w) as u32, (i / w) as u32, Luma([255]));
                }
            }
        }
        // Glare on print leaves holes that are smaller than those of letters.
        let paper: Vec<u8> = ink.pixels().map(|p| u8::from(p.0[0] >= INK)).collect();
        for hole in components(&paper, w, h).into_iter().filter(|c| c.pixels.len() < 14) {
            for i in hole.pixels {
                ink.put_pixel((i % w) as u32, (i / w) as u32, Luma([0]));
            }
        }
        Self { ink, pictures }
    }
}

/// Ink as dark on white. The tracer's threshold is where a line is almost half as
/// dark as the ink around it.
fn darkness(color: &RgbImage) -> GrayImage {
    let (w, h) = color.dimensions();
    let (sw, sh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
    let gray = image::imageops::grayscale(color);
    let small = image::imageops::resize(&gray, sw, sh, FilterType::Triangle);
    let (bw, bh) = (sw as usize, sh as usize);
    let paper = spread_value(&spread_value(small.as_raw(), bw, bh, 12, true), bw, bh, 12, false);
    let paper = box_blur(&paper, bw, bh, 6);
    let peak: Vec<u8> = small.pixels().zip(&paper).map(|(g, &p)| (255.0 * (1.0 - f32::from(g.0[0]) / f32::from(p.max(40)))).max(0.0) as u8).collect();
    let peak = box_blur(&spread_value(&peak, bw, bh, 4, true), bw, bh, 4);
    let map = |data: Vec<u8>| image::imageops::resize(&GrayImage::from_raw(sw, sh, data).expect("one byte per block"), w, h, FilterType::Triangle);
    let (paper, peak) = (map(paper), map(peak));
    // Without the grain of the paper.
    let mut out = image::imageops::blur(&gray, 0.9);
    for ((g, paper), peak) in out.pixels_mut().zip(paper.pixels()).zip(peak.pixels()) {
        let dark = 1.0 - f32::from(g.0[0]) / f32::from(paper.0[0].max(40));
        // Weaker than a tenth is the print on the back.
        let limit = (f32::from(peak.0[0]) / 255.0 * 0.42).max(0.1);
        g.0[0] = ((1.5 - dark / limit).clamp(0.0, 1.0) * 255.0) as u8;
    }
    out
}

/// Pictures, and a small mask of fingers and other things at the edge, with its size.
fn solid(color: &RgbImage) -> (Vec<[u32; 4]>, Vec<u8>, (u32, u32)) {
    let small = fit(color, SMALL);
    let (w, h) = (small.width() as usize, small.height() as usize);
    let paper = [0, 1, 2].map(|c| {
        let mut values: Vec<f32> = small.pixels().map(|p| f32::from(p.0[c])).collect();
        // The usual color of the lighter part of the page.
        let middle = median(&mut values);
        let mut light: Vec<f32> = values.into_iter().filter(|&v| v >= middle).collect();
        median(&mut light).max(40.0)
    });
    let other: Vec<u8> = small.pixels().map(|p| u8::from((0..3).any(|c| 1.0 - f32::from(p.0[c]) / paper[c] > 0.16))).collect();
    // Writing is thinner than this and disappears.
    let core = spread_value(&spread_value(&other, w, h, 3, false), w, h, 3, true);
    let joined = spread_value(&spread_value(&core, w, h, 4, true), w, h, 4, false);
    let mut pictures: Vec<[usize; 4]> = Vec::new();
    let mut foreign = vec![0; w * h];
    for part in components(&joined, w, h) {
        let [x0, y0, x1, y1] = part.bounds;
        let edge = x0 <= 2 || y0 <= 2 || x1 + 3 >= w || y1 + 3 >= h;
        if edge && part.pixels.len() * 12 < w * h {
            part.pixels.iter().for_each(|&i| foreign[i] = 1);
        } else if part.pixels.len() * 250 > w * h && (x1 - x0).min(y1 - y0) >= 11 {
            // With its rim, which would look like a line.
            pictures.push([x0.saturating_sub(1), y0.saturating_sub(1), x1 + 2, y1 + 2]);
        }
    }
    // Parts of one picture.
    let near = SMALL as usize / 25;
    while let Some((a, b)) = (0..pictures.len()).flat_map(|b| (0..b).map(move |a| (a, b))).find(|&(a, b)| {
        let (a, b) = (pictures[a], pictures[b]);
        (0..2).all(|i| a[i] <= b[i + 2] + near && b[i] <= a[i + 2] + near)
    }) {
        let b = pictures.swap_remove(b);
        let a = &mut pictures[a];
        *a = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
    }
    let (fx, fy) = (color.width() as f32 / w as f32, color.height() as f32 / h as f32);
    let place = |v: usize, f: f32, most: u32| ((v as f32 * f).round() as u32).min(most);
    let pictures = pictures.into_iter().map(|[l, t, r, b]| {
        [place(l, fx, color.width()), place(t, fy, color.height()), place(r, fx, color.width()), place(b, fy, color.height())]
    });
    // With their shadow.
    (pictures.collect(), spread_value(&foreign, w, h, 9, true), small.dimensions())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    const PAPER: Rgb<u8> = Rgb([244, 240, 225]);

    fn bar(page: &mut RgbImage, [x, y, w, h]: [u32; 4], color: [u8; 3]) {
        for py in y..y + h {
            for px in x..x + w {
                page.put_pixel(px, py, Rgb(color));
            }
        }
    }

    fn dark(ink: &GrayImage, x: u32, y: u32) -> bool {
        ink.get_pixel(x, y).0[0] < INK
    }

    #[test]
    fn faint_print_stays_whole_and_the_back_stays_away() {
        let mut page = RgbImage::from_pixel(1000, 1400, PAPER);
        bar(&mut page, [200, 200, 400, 12], [40, 40, 45]);
        // A quarter as dark, and what shines through from the back.
        bar(&mut page, [200, 600, 400, 12], [188, 185, 175]);
        bar(&mut page, [200, 1000, 400, 12], [230, 226, 212]);
        let ink = Drawing::find(&page).ink;
        assert!((210..590).all(|x| dark(&ink, x, 206) && dark(&ink, x, 606) && !dark(&ink, x, 1006)));
    }

    #[test]
    fn pictures_are_no_ink_and_fingers_are_nothing() {
        let mut page = RgbImage::from_pixel(1000, 1400, PAPER);
        bar(&mut page, [300, 300, 400, 300], [80, 110, 200]);
        bar(&mut page, [100, 1250, 90, 150], [225, 160, 130]);
        bar(&mut page, [300, 900, 300, 10], [40, 40, 45]);
        let found = Drawing::find(&page);
        let [picture] = found.pictures[..] else { panic!("{:?}", found.pictures) };
        assert!(picture.iter().zip([300, 300, 700, 600]).all(|(a, b)| a.abs_diff(b) < 12), "{picture:?}");
        let left = found.ink.enumerate_pixels().filter(|p| p.2.0[0] < INK).all(|(x, y, _)| (297..=602).contains(&x) && (897..=912).contains(&y));
        assert!(left && dark(&found.ink, 400, 905));
    }
}
