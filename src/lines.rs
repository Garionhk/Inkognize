//! Where each line of writing is on a cleaned page.
//!
//! The model gives good text but poor positions. So lines are found in the
//! picture, and then matched with the text by their order and length.

use image::{GrayImage, imageops::FilterType};

/// Left, top, right, bottom, each from 0 to 1.
pub type Area = [f32; 4];

const HEIGHT: u32 = 1000;

/// Find the lines in dark ink on white, from top to bottom.
pub fn detect(page: &GrayImage) -> Vec<Area> {
    let w = (page.width() * HEIGHT / page.height().max(1)).max(1);
    let small = image::imageops::resize(page, w, HEIGHT, FilterType::Triangle);
    let (w, h) = (w as usize, HEIGHT as usize);
    let mut ink: Vec<bool> = small.pixels().map(|p| p.0[0] < 170).collect();
    remove_rules(&mut ink, w, h);

    // Strokes first, then strokes side by side become lines.
    let mut marks: Vec<[usize; 4]> = Vec::new();
    let mut seen = vec![false; ink.len()];
    for start in 0..ink.len() {
        if !ink[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut todo = vec![start];
        let mut b = [w, h, 0, 0];
        let mut size = 0;
        while let Some(i) = todo.pop() {
            size += 1;
            let (x, y) = (i % w, i / w);
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let n = ny * w + nx;
                    if ink[n] && !seen[n] {
                        seen[n] = true;
                        todo.push(n);
                    }
                }
            }
        }
        // Dust, and drawings or frames.
        if size >= 4 && b[3] - b[1] < 90 {
            marks.push(b);
        }
    }
    let tall: Vec<usize> = marks.iter().map(|b| b[3] - b[1] + 1).filter(|&t| t >= 6).collect();
    let Some(usual) = middle(tall) else { return Vec::new() };

    // Large marks start lines, so that dots and accents join instead of leading.
    marks.sort_by_key(|b| (b[3] - b[1] + 1 < usual / 2, b[0]));
    let mut lines: Vec<[usize; 4]> = Vec::new();
    for m in marks {
        lines.push(m);
    }
    loop {
        let mut joined = false;
        let mut i = 0;
        while i < lines.len() {
            let mut j = i + 1;
            while j < lines.len() {
                if beside(&lines[i], &lines[j], usual) {
                    let b = lines.swap_remove(j);
                    let a = &mut lines[i];
                    *a = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
                    joined = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        if !joined {
            break;
        }
    }
    lines.retain(|b| b[2] - b[0] >= usual && b[3] - b[1] + 1 >= usual / 2);
    lines.sort_by_key(|b| (b[1] + b[3], b[0]));
    let (w, h) = (w as f32, h as f32);
    lines.iter().map(|b| [b[0] as f32 / w, b[1] as f32 / h, (b[2] + 1) as f32 / w, (b[3] + 1) as f32 / h]).collect()
}

/// Printed lines that cleaning left: long and thin.
fn remove_rules(ink: &mut [bool], w: usize, h: usize) {
    for y in 0..h {
        let mut x = 0;
        while x < w {
            let start = x;
            while x < w && ink[y * w + x] {
                x += 1;
            }
            if x - start > w / 8 {
                ink[y * w + start..y * w + x].fill(false);
            }
            x += 1;
        }
    }
}

/// Whether two parts belong to the same line.
fn beside(a: &[usize; 4], b: &[usize; 4], usual: usize) -> bool {
    let shared = (a[3].min(b[3]) + 1).saturating_sub(a[1].max(b[1]));
    let least = (a[3] - a[1]).min(b[3] - b[1]) + 1;
    let gap = a[0].max(b[0]).saturating_sub(a[2].min(b[2]));
    let height = a[3].max(b[3]) - a[1].min(b[1]) + 1;
    shared * 2 > least && gap < usual * 3 && height < usual * 4
}

fn middle(mut values: Vec<usize>) -> Option<usize> {
    let at = values.len() / 2;
    (!values.is_empty()).then(|| *values.select_nth_unstable(at).1)
}

/// The place of each line of a text, where one fits. Both are in reading order.
pub fn align(text: &str, areas: &[Area]) -> Vec<Option<Area>> {
    let lengths: Vec<f32> = text.lines().map(length).collect();
    let mut out = vec![None; lengths.len()];
    let widths: Vec<f32> = areas.iter().map(|a| a[2] - a[0]).collect();
    let total: f32 = lengths.iter().sum();
    if total == 0.0 || areas.is_empty() {
        return out;
    }
    let scale = widths.iter().sum::<f32>() / total;
    let (n, m) = (lengths.len(), areas.len());
    const SKIP: f32 = 0.6;
    // The cheapest way to match the first i lines with the first j areas.
    let mut cost = vec![vec![0.0f32; m + 1]; n + 1];
    let pair = |i: usize, j: usize| {
        if lengths[i] == 0.0 { f32::INFINITY } else { (lengths[i] * scale / widths[j]).ln().abs() }
    };
    let skip = |i: usize| if lengths[i] == 0.0 { 0.0 } else { SKIP };
    for i in 0..=n {
        for j in 0..=m {
            cost[i][j] = match (i, j) {
                (0, 0) => 0.0,
                (0, _) => cost[0][j - 1] + SKIP,
                (_, 0) => cost[i - 1][0] + skip(i - 1),
                _ => (cost[i - 1][j - 1] + pair(i - 1, j - 1)).min(cost[i - 1][j] + skip(i - 1)).min(cost[i][j - 1] + SKIP),
            };
        }
    }
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        if cost[i][j] == cost[i - 1][j - 1] + pair(i - 1, j - 1) {
            out[i - 1] = Some(areas[j - 1]);
            i -= 1;
            j -= 1;
        } else if cost[i][j] == cost[i - 1][j] + skip(i - 1) {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    out
}

/// Chinese characters are about twice as wide as letters.
/// Lines of signs alone, such as empty table cells, have no certain place.
fn length(line: &str) -> f32 {
    if !line.contains(char::is_alphanumeric) {
        return 0.0;
    }
    line.trim().chars().map(|c| if c as u32 >= 0x2e80 { 2.0 } else { 1.0 }).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines of small strokes, given as (left, top, strokes).
    fn page(lines: &[(u32, u32, u32)]) -> GrayImage {
        let mut image = GrayImage::from_pixel(700, 1000, image::Luma([255]));
        for &(x0, y0, n) in lines {
            for k in 0..n {
                for y in 0..16 {
                    for x in 0..3 {
                        image.put_pixel(x0 + k * 10 + x, y0 + y, image::Luma([20]));
                    }
                }
            }
        }
        image
    }

    #[test]
    fn lines_are_found_in_order() {
        let mut image = page(&[(100, 300, 30), (100, 100, 20), (120, 340, 10)]);
        for x in 0..700 {
            image.put_pixel(x, 200, image::Luma([90]));
        }
        let found = detect(&image);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!((found[0][1] - 0.1).abs() < 0.005 && (found[1][1] - 0.3).abs() < 0.005);
        assert!((found[1][2] - 393.0 / 700.0).abs() < 0.01);
        assert_eq!(detect(&page(&[])), Vec::<Area>::new());
    }

    #[test]
    fn text_is_matched_even_when_something_is_missing() {
        let at = |y: f32, width: f32| [0.1, y, 0.1 + width, y + 0.02];
        let areas = [at(0.1, 0.2), at(0.2, 0.6), at(0.3, 0.1), at(0.4, 0.5)];
        // The short third area is a scribble without a line of text.
        let text = "twenty letters here.\n\nsixty letters are in this line, which makes it a long one !!\n五十個字母寬的一行文字需要二十五個中文字才能夠剛好填滿";
        assert_eq!(align(text, &areas), [Some(areas[0]), None, Some(areas[1]), Some(areas[3])]);
        assert_eq!(align("", &areas), []);
        assert_eq!(align("a", &[]), [None]);
    }
}
