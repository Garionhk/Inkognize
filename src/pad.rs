//! What is drawn in the app itself: a sheet of its own, or on top of a typed
//! note. Strokes are lines with a width at every point. The browser draws them
//! the same way, see `web/pad.js`.

use image::RgbImage;
use krilla::{
    Document,
    color::rgb,
    geom::{PathBuilder, Size, Transform},
    image::Image,
    num::NormalizedF32,
    page::PageSettings,
    paint::{Fill, FillRule, LineCap, LineJoin, Stroke as Pen},
    surface::Surface,
};
use serde::{Deserialize, Serialize};

use crate::{
    error::{Error, Result},
    export::{Fonts, rectangle},
    imaging, pdf,
};

/// Files of a note with pictures of its sheets, as the drawing looks on them.
const SHEET: &str = "~drawing-";
/// Height of a sheet for a width of 1.
const TALL: f32 = 1.4142;
const LINES: (u8, u8, u8) = (214, 206, 190);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Paper {
    Plain,
    Ruled,
    Grid,
    Dots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Pen,
    /// See-through.
    Marker,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub tool: Tool,
    /// `#rrggbb`
    pub color: String,
    /// The part of the note it belongs to, such as a paragraph. Its heights count from the top of that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<usize>,
    /// Across, down, and the width of the line there.
    pub points: Vec<[f32; 3]>,
}

/// Something of the note under the drawing, where the browser had it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Words of one line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Or the name of a picture.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub picture: String,
    /// Left, top, right, bottom.
    pub area: [f32; 4],
    /// Of the letters.
    #[serde(default)]
    pub size: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ink {
    pub width: f32,
    pub height: f32,
    pub paper: Paper,
    pub strokes: Vec<Stroke>,
    /// Where the parts of the note start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tops: Vec<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Item>,
}

fn failed(e: impl std::fmt::Debug) -> Error {
    Error::Internal(format!("drawing: {e:?}"))
}

fn channels(color: &str) -> Option<(u8, u8, u8)> {
    let hex = color.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let part = |n: usize| u8::from_str_radix(&hex[n..n + 2], 16).ok();
    Some((part(0)?, part(2)?, part(4)?))
}

fn opacity(tool: Tool) -> f32 {
    match tool {
        Tool::Pen => 1.0,
        Tool::Marker => 0.35,
    }
}

/// Whether a file of a note is a picture of its drawing.
pub fn is_sheet(name: &str) -> bool {
    name.starts_with(SHEET)
}

impl Ink {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
    }

    /// Whether this can have come from the app.
    pub fn check(&self) -> Result<()> {
        let fine = |v: f32| v.is_finite() && v.abs() <= 1e6;
        let sane = (100.0..=5000.0).contains(&self.width)
            && self.height.is_finite()
            && self.height >= self.width * 0.1
            && self.height <= 500_000.0
            && self.strokes.iter().map(|s| s.points.len()).sum::<usize>() <= 5_000_000
            && self.strokes.iter().all(|s| {
                !s.points.is_empty() && channels(&s.color).is_some() && s.at.is_none_or(|at| at < self.tops.len())
                    && s.points.iter().all(|p| fine(p[0]) && fine(p[1]) && (0.05..=500.0).contains(&p[2]))
            })
            && self.tops.iter().all(|t| fine(*t))
            && self.items.iter().all(|i| fine(i.size) && i.area.iter().all(|v| fine(*v)));
        if sane { Ok(()) } else { Err(Error::Bad("bad_request")) }
    }

    /// Draw lines of the same width at once: `line` gets the stroke, the width, and its points on the sheet.
    fn runs(&self, mut line: impl FnMut(&Stroke, f32, &[[f32; 2]])) {
        for stroke in &self.strokes {
            let top = stroke.at.and_then(|at| self.tops.get(at)).copied().unwrap_or(0.0);
            let points: Vec<[f32; 2]> = stroke.points.iter().map(|p| [p[0], p[1] + top]).collect();
            if let [only] = points[..] {
                line(stroke, stroke.points[0][2], &[only, [only[0] + 0.1, only[1]]]);
            }
            let mut from = 0;
            for n in 1..points.len() {
                let width = stroke.points[n][2];
                if n + 1 == points.len() || stroke.points[n + 1][2] != width {
                    line(stroke, width, &points[from..=n]);
                    from = n;
                }
            }
        }
    }

    /// The lines of the paper, as from and to. Dots are very short ones.
    fn rules(&self) -> Vec<[f32; 4]> {
        let (w, h) = (self.width, self.height);
        let step = w / if self.paper == Paper::Ruled { 25.0 } else { 40.0 };
        let steps = |to: f32| (1..).map(move |n| n as f32 * step).take_while(move |v| *v < to - 1.0);
        match self.paper {
            Paper::Plain => Vec::new(),
            Paper::Ruled => steps(h).skip(1).map(|y| [0.0, y, w, y]).collect(),
            Paper::Grid => steps(h).map(|y| [0.0, y, w, y]).chain(steps(w).map(|x| [x, 0.0, x, h])).collect(),
            Paper::Dots => steps(h).flat_map(|y| steps(w).map(move |x| [x, y, x + 0.1, y])).collect(),
        }
    }

    fn rule_width(&self) -> f32 {
        if self.paper == Paper::Dots { 3.0 } else { 1.0 }
    }

    /// The paper and the strokes, one unit for each of the sheet.
    pub fn draw(&self, surface: &mut Surface) {
        let mut line = |(r, g, b), width, opacity, points: &[[f32; 2]]| {
            let mut path = PathBuilder::new();
            path.move_to(points[0][0], points[0][1]);
            for p in &points[1..] {
                path.line_to(p[0], p[1]);
            }
            surface.set_fill(None);
            surface.set_stroke(Some(Pen {
                paint: rgb::Color::new(r, g, b).into(),
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                opacity: NormalizedF32::new(opacity).unwrap_or(NormalizedF32::ONE),
                ..Pen::default()
            }));
            if let Some(path) = path.finish() {
                surface.draw_path(&path);
            }
        };
        for [x, y, to_x, to_y] in self.rules() {
            line(LINES, self.rule_width(), 1.0, &[[x, y], [to_x, to_y]]);
        }
        self.runs(|stroke, width, points| line(channels(&stroke.color).unwrap_or_default(), width, opacity(stroke.tool), points));
        surface.set_stroke(None);
    }

    /// The strokes as shapes that other programs can edit.
    pub fn svg(&self) -> String {
        let (w, h) = (self.width, self.height);
        let mut out = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" fill="none" stroke-linecap="round" stroke-linejoin="round">"#
        );
        self.runs(|stroke, width, points| {
            let path: Vec<String> = points.iter().map(|p| format!("{:.1} {:.1}", p[0], p[1])).collect();
            let see = if stroke.tool == Tool::Marker { r#" stroke-opacity="0.35""# } else { "" };
            out += &format!(r#"<path d="M{}" stroke="{}" stroke-width="{width}"{see}/>"#, path.join("L"), stroke.color);
        });
        out + "</svg>"
    }

    /// A sheet that was drawn by hand, as a picture that can be read and shown like a photographed page.
    pub fn picture(&self) -> Result<RgbImage> {
        let mut document = Document::new();
        let size = Size::from_wh(self.width, self.height).ok_or_else(|| failed("empty sheet"))?;
        let mut page = document.start_page_with(PageSettings::new(size));
        let mut surface = page.surface();
        self.draw(&mut surface);
        surface.finish();
        page.finish();
        pdf::page(document.finish().map_err(failed)?, 1)
    }

    /// The same strokes without the lines of the paper, which are no writing.
    pub fn plain(&self) -> Self {
        Self { paper: Paper::Plain, ..self.clone() }
    }

    /// Only what was written, in black on white.
    pub fn black(&self) -> Result<image::GrayImage> {
        let mut black = self.plain();
        black.strokes.retain(|s| s.tool == Tool::Pen);
        for stroke in &mut black.strokes {
            stroke.color = "#000000".into();
        }
        Ok(image::DynamicImage::from(black.picture()?).into_luma8())
    }

    /// Where a note is cut into sheets: not through a line, a picture or a stroke if that is possible.
    fn cuts(&self) -> Vec<f32> {
        let most = self.width * TALL;
        let mut things: Vec<(f32, f32)> = self.items.iter().map(|i| (i.area[1], i.area[3])).collect();
        for stroke in &self.strokes {
            let top = stroke.at.and_then(|at| self.tops.get(at)).copied().unwrap_or(0.0);
            let range = stroke.points.iter().fold((f32::MAX, f32::MIN), |r, p| (r.0.min(p[1] - p[2] / 2.0), r.1.max(p[1] + p[2] / 2.0)));
            things.push((range.0 + top, range.1 + top));
        }
        let mut cuts = vec![0.0];
        let mut from = 0.0;
        while self.height > from + most + 1.0 {
            let mut cut = from + most;
            while let Some(higher) = things.iter().filter(|t| t.0 < cut && t.1 > cut).map(|t| t.0).reduce(f32::min) {
                cut = higher;
            }
            if cut < from + most * 0.4 {
                cut = from + most;
            }
            cuts.push(cut);
            from = cut;
        }
        cuts.push(self.height);
        cuts
    }

    /// Set a typed note with its drawing on as many pages as it needs, everything where it was in the browser.
    pub(crate) fn typed(&self, document: &mut Document, fonts: &Fonts, tall: f32, mut picture: impl FnMut(&str) -> Option<RgbImage>) -> Result<()> {
        let scale = tall / (self.width * TALL);
        let size = Size::from_wh(self.width * scale, tall).ok_or_else(|| failed("empty sheet"))?;
        let mut pictures = std::collections::HashMap::new();
        for item in self.items.iter().filter(|i| !i.picture.is_empty()) {
            if !pictures.contains_key(&item.picture) && let Some(found) = picture(&item.picture) {
                let jpeg = imaging::jpeg(&imaging::fit(&found, 2000).into(), 88);
                pictures.insert(&item.picture, Image::from_jpeg(jpeg.into(), true).map_err(failed)?);
            }
        }
        for cut in self.cuts().windows(2) {
            let (top, bottom) = (cut[0], cut[1]);
            let mut page = document.start_page_with(PageSettings::new(size));
            let mut surface = page.surface();
            surface.push_transform(&Transform::from_row(scale, 0.0, 0.0, scale, 0.0, 0.0));
            let part = rectangle(self.width, bottom - top).ok_or_else(|| failed("empty sheet"))?;
            surface.push_clip_path(&part, &FillRule::NonZero);
            surface.push_transform(&Transform::from_translate(0.0, -top));
            for item in self.items.iter().filter(|i| i.area[3] > top && i.area[1] < bottom) {
                let [left, up, right, low] = item.area;
                if let Some(image) = pictures.get(&item.picture) {
                    if let Some(size) = Size::from_wh(right - left, low - up) {
                        surface.push_transform(&Transform::from_translate(left, up));
                        surface.draw_image(image.clone(), size);
                        surface.pop();
                    }
                    continue;
                }
                surface.set_fill(Some(Fill { paint: rgb::Color::new(33, 29, 29).into(), opacity: NormalizedF32::ONE, rule: FillRule::NonZero }));
                let words = if item.picture.is_empty() { item.text.clone() } else { format!("[{}]", item.picture) };
                fonts.draw(&mut surface, &words, item.area, Some(item.size.clamp(4.0, 200.0)));
            }
            self.draw(&mut surface);
            surface.pop();
            surface.pop();
            surface.pop();
            surface.finish();
            page.finish();
        }
        Ok(())
    }

    /// The sheets of a typed note with its drawing as pictures, for programs that can't draw on notes.
    pub fn sheets(&self, picture: impl FnMut(&str) -> Option<RgbImage>) -> Result<Vec<(String, &'static str, Vec<u8>)>> {
        let mut document = Document::new();
        self.typed(&mut document, &Fonts::load()?, 595.0, picture)?;
        let file = document.finish().map_err(failed)?;
        let count = pdf::count(file.clone())?;
        (1..=count)
            .map(|n| Ok((format!("{SHEET}{n:03}.jpg"), "image/jpeg", imaging::jpeg(&imaging::fit(&pdf::page(file.clone(), n)?, 2200).into(), 88))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink(points: Vec<[f32; 3]>) -> Ink {
        Ink {
            width: 500.0,
            height: 700.0,
            paper: Paper::Plain,
            strokes: vec![Stroke { tool: Tool::Pen, color: "#c02020".into(), at: None, points }],
            tops: Vec::new(),
            items: Vec::new(),
        }
    }

    #[test]
    fn strokes_are_where_they_were_drawn() {
        let mut ink = ink(vec![[100.0, 100.0, 10.0], [400.0, 100.0, 10.0]]);
        let picture = ink.picture().unwrap();
        let scale = picture.width() as f32 / 500.0;
        let at = |p: &RgbImage, x: f32, y: f32| p.get_pixel((x * scale) as u32, (y * scale) as u32).0;
        assert_eq!(at(&picture, 250.0, 100.0), [0xc0, 0x20, 0x20]);
        assert_eq!(at(&picture, 250.0, 120.0), [255; 3]);
        assert!(ink.svg().contains(r##"d="M100.0 100.0L400.0 100.0" stroke="#c02020" stroke-width="10""##));

        // With its paragraph, a stroke moves down.
        ink.tops = vec![0.0, 200.0];
        ink.strokes[0].at = Some(1);
        ink.check().unwrap();
        assert_eq!(at(&ink.picture().unwrap(), 250.0, 300.0), [0xc0, 0x20, 0x20]);
        ink.strokes[0].at = Some(2);
        assert!(ink.check().is_err());
    }

    #[test]
    fn one_point_is_a_dot_and_every_width_is_drawn() {
        let mut widths = Vec::new();
        ink(vec![[5.0, 5.0, 3.0]]).runs(|_, w, p| widths.push((w, p.len())));
        ink(vec![[0.0, 0.0, 1.0], [1.0, 0.0, 2.0], [2.0, 0.0, 2.0], [3.0, 0.0, 4.0]]).runs(|_, w, p| widths.push((w, p.len())));
        assert_eq!(widths, [(3.0, 2), (2.0, 3), (4.0, 2)]);
    }

    #[test]
    fn nothing_impossible_is_stored() {
        for bad in [[f32::NAN, 0.0, 1.0], [0.0, f32::INFINITY, 1.0], [0.0, 0.0, 0.0], [0.0, 0.0, 9999.0]] {
            assert!(ink(vec![bad]).check().is_err());
        }
        let mut other = ink(vec![[1.0, 1.0, 1.0]]);
        other.strokes[0].color = "red\"/>".into();
        assert!(other.check().is_err());
    }

    #[test]
    fn sheets_are_cut_between_lines() {
        let mut ink = ink(vec![[10.0, 690.0, 2.0], [10.0, 730.0, 2.0]]);
        ink.height = 1500.0;
        ink.items = vec![Item { text: "a".into(), picture: String::new(), area: [0.0, 680.0, 20.0, 700.0], size: 17.0 }];
        let cuts = ink.cuts();
        // The stroke would be cut at 707, and above it is a line of text.
        assert_eq!(cuts[..2], [0.0, 680.0]);
        assert_eq!(cuts.last(), Some(&1500.0));
    }
}
