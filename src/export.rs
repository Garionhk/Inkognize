//! Pages as files for other programs. These files are not encrypted, so they
//! are only sent to the browser and never stored by the server.

use std::io::Write;

use image::{DynamicImage, GrayImage, ImageDecoder, ImageReader, RgbImage, imageops::FilterType};
use krilla::{
    Document,
    color::rgb,
    geom::{Path, PathBuilder, Point, Size, Transform},
    image::Image,
    num::NormalizedF32,
    page::PageSettings,
    paint::{Fill, FillRule},
    surface::Surface,
    text::{Font, TextDirection},
};
use serde::Deserialize;
use vtracer::{Color, ColorImage, Config, Pipeline, Preset, VectorDoc, ir::{Paint, PathCmd, Shape}};
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{
    digest::Digest,
    drawing::Drawing,
    error::{Error, Result},
    imaging::fit,
    ink::Pens,
    lines::Area,
    markdown::{Block, blocks, replace_pictures},
    notes,
    pad::{Ink, is_sheet},
    store::Vault,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// The scan with hidden text that can be searched and copied.
    Scan,
    /// Traced ink.
    Vector,
    /// Typed text where the writing was, and traced drawings.
    Text,
    Svg,
    Markdown,
    /// A ZIP with a Markdown file and a picture for every page.
    Notes,
    Docx,
}

pub struct Page {
    pub version: i64,
    /// Such as `A01-12`, or empty for an unsorted page.
    pub label: String,
    pub notebook: String,
    pub text: String,
    pub digest: Digest,
    /// Local time of the photo, such as `2026-12-27T14:33:00`.
    pub created: String,
    /// The file of the color picture.
    pub picture: String,
    /// The text or what it is about is still to be read.
    pub waiting: bool,
    /// A note without a photo. Its text is Markdown.
    pub typed: bool,
    /// Pictures in a typed note: their names and files.
    pub files: Vec<(String, String)>,
    /// What was drawn in the app, on a typed note or as a sheet of its own.
    pub ink: Option<Ink>,
}

pub struct Exported {
    pub extension: &'static str,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Height of an A5 page. The real size of the paper is unknown.
const HEIGHT: f32 = 595.0;

fn failed(e: impl std::fmt::Debug) -> Error {
    Error::Internal(format!("export: {e:?}"))
}

pub fn export(vault: &Vault, pages: &[Page], format: Format) -> Result<Exported> {
    let (extension, mime, bytes) = match format {
        Format::Markdown => ("md", "text/markdown; charset=utf-8", markdown(pages).into_bytes()),
        Format::Notes => ("zip", "application/zip", notes::zip(vault, pages)?),
        Format::Docx => ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", docx(pages)?),
        // There is no ink in typed notes that nobody has drawn on.
        Format::Svg if pages.iter().all(|p| p.typed && p.ink.is_none()) => return Err(Error::Bad("no_ink")),
        Format::Svg => match pages {
            [page] => ("svg", "image/svg+xml", svg(vault, page)?.into_bytes()),
            _ => ("zip", "application/zip", svgs(vault, pages)?),
        },
        Format::Scan | Format::Vector | Format::Text => ("pdf", "application/pdf", pdf(vault, pages, format)?),
    };
    Ok(Exported { extension, mime, bytes })
}

// ---- traced ink ----

fn color(vault: &Vault, page: &Page) -> Result<RgbImage> {
    let (_, bytes) = vault.read_file(&vault.version_file(page.version, "color")?)?;
    Ok(image::load_from_memory(&bytes).map_err(failed)?.into_rgb8())
}

fn tracer() -> Config {
    Config { filter_speckle: 2, simplify: Some(0.8), path_precision: Some(1), ..Config::from_preset(Preset::Bw) }
}

fn pixels(image: &GrayImage) -> ColorImage {
    let mut out = ColorImage::new_w_h(image.width() as usize, image.height() as usize);
    out.pixels = image.pixels().flat_map(|p| [p.0[0], p.0[0], p.0[0], 255]).collect();
    out
}

/// Trace the ink of each pen on its own, in its color. In an SVG each pen is
/// a group, so it can be selected or recolored at once.
fn trace(tracer: &Pipeline, drawing: &Drawing, color: &RgbImage) -> Result<VectorDoc> {
    let ink = &drawing.ink;
    let pens = Pens::find(color, ink);
    let mut out = VectorDoc::new(ink.width(), ink.height());
    // A washed-out photo makes black print gray. All pens get the same push,
    // so a pencil stays lighter than the pen next to it.
    let light = |c: &[u8; 3]| (f32::from(c[0]) * 299.0 + f32::from(c[1]) * 587.0 + f32::from(c[2]) * 114.0) / 1000.0;
    let darkest = pens.colors.iter().map(light).fold(244.0, f32::min);
    let push = (190.0 / (244.0 - darkest).max(1.0)).clamp(1.0, 1.8);
    for &[left, top, right, bottom] in &drawing.pictures {
        out.shapes.append(&mut picture(&image::imageops::crop_imm(color, left, top, right - left, bottom - top).to_image(), left, top)?);
    }
    for (pen, color) in pens.colors.iter().enumerate() {
        let [r, g, b] = color.map(|c| (244.0 - (244.0 - f32::from(c)) * push).clamp(0.0, 255.0) as u8);
        // At twice the size, small print gets round letters instead of steps.
        let layer = pens.layer(ink, pen);
        let large = image::imageops::resize(&layer, layer.width() * 2, layer.height() * 2, FilterType::CatmullRom);
        let mut doc = tracer.run(&pixels(&large)).map_err(failed)?;
        for shape in &mut doc.shapes {
            shape.paint = Paint::Solid(Color::new(r, g, b));
            place(shape, 0.5, 0.0, 0.0);
        }
        out.shapes.append(&mut doc.shapes);
    }
    Ok(out)
}

/// Trace a printed picture as areas of color.
fn picture(image: &RgbImage, left: u32, top: u32) -> Result<Vec<Shape>> {
    // The grain of print and camera would become thousands of dots.
    let small = fit(image, 900);
    let small = image::imageops::blur(&small, 0.8);
    let config = Config { filter_speckle: 3, color_precision: 7, layer_difference: 12, simplify: Some(0.5), path_precision: Some(1), ..Config::default() };
    let mut colors = ColorImage::new_w_h(small.width() as usize, small.height() as usize);
    colors.pixels = small.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2], 255]).collect();
    let mut doc = config.build().map_err(failed)?.run(&colors).map_err(failed)?;
    let scale = f64::from(image.width()) / f64::from(small.width());
    for shape in &mut doc.shapes {
        place(shape, scale, left.into(), top.into());
    }
    Ok(doc.shapes)
}

fn place(shape: &mut Shape, scale: f64, left: f64, top: f64) {
    for command in shape.path.subpaths.iter_mut().flat_map(|s| &mut s.commands) {
        let points: &mut [_] = match command {
            PathCmd::MoveTo(p) | PathCmd::LineTo(p) => &mut [p],
            PathCmd::CubicTo(a, b, p) => &mut [a, b, p],
            PathCmd::Close => &mut [],
        };
        for p in points {
            p.x = p.x * scale + left;
            p.y = p.y * scale + top;
        }
    }
}

/// A page after `imaging::clean` as an SVG.
pub fn draw(color: &RgbImage) -> Result<String> {
    let tracer = tracer().build().map_err(failed)?;
    Ok(tracer.writer.write(&trace(&tracer, &Drawing::find(color), color)?))
}

fn svg(vault: &Vault, page: &Page) -> Result<String> {
    match &page.ink {
        Some(ink) => Ok(ink.svg()),
        None => draw(&color(vault, page)?),
    }
}

fn svgs(vault: &Vault, pages: &[Page]) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (n, page) in pages.iter().filter(|p| !p.typed || p.ink.is_some()).enumerate() {
        // Several pages may have no number.
        let name = format!("{:03} {}.svg", n + 1, if page.label.is_empty() { "page" } else { &page.label });
        zip.start_file(name, SimpleFileOptions::default()).map_err(failed)?;
        zip.write_all(svg(vault, page)?.as_bytes())?;
    }
    Ok(zip.finish().map_err(failed)?.into_inner())
}

/// Draw traced ink. One unit is one pixel of the traced image.
fn draw_ink(surface: &mut Surface, doc: &VectorDoc) {
    for shape in &doc.shapes {
        let color = shape.paint.color();
        surface.set_fill(Some(fill(rgb::Color::new(color.r, color.g, color.b))));
        let mut path = PathBuilder::new();
        for command in shape.path.subpaths.iter().flat_map(|s| &s.commands) {
            let f = |v: f64| v as f32;
            match command {
                PathCmd::MoveTo(p) => path.move_to(f(p.x), f(p.y)),
                PathCmd::LineTo(p) => path.line_to(f(p.x), f(p.y)),
                PathCmd::CubicTo(a, b, p) => path.cubic_to(f(a.x), f(a.y), f(b.x), f(b.y), f(p.x), f(p.y)),
                PathCmd::Close => path.close(),
            }
        }
        if let Some(path) = path.finish() {
            surface.draw_path(&path);
        }
    }
}

fn fill(color: rgb::Color) -> Fill {
    Fill { paint: color.into(), opacity: NormalizedF32::ONE, rule: FillRule::NonZero }
}

pub(crate) fn rectangle(width: f32, height: f32) -> Option<Path> {
    let mut path = PathBuilder::new();
    path.move_to(0.0, 0.0);
    path.line_to(width, 0.0);
    path.line_to(width, height);
    path.line_to(0.0, height);
    path.close();
    path.finish()
}

// ---- PDF ----

/// A font with the widths of its characters.
struct Face {
    font: Font,
    data: Vec<u8>,
    index: u32,
}

impl Face {
    fn load(path: &str, index: u32) -> Option<Self> {
        let data = std::fs::read(path).ok()?;
        let variable = ttf_parser::Face::parse(&data, index).ok()?.is_variable();
        let font = if variable {
            // The default of some variable fonts is their thinnest weight.
            Font::new_variable(data.clone().into(), index, &[(krilla::text::Tag::new(b"wght"), 400.0)])
        } else {
            Font::new(data.clone().into(), index)
        };
        Some(Self { font: font?, data, index })
    }
}

pub(crate) struct Fonts(Vec<Face>);

impl Fonts {
    /// Fonts of this computer: the first has nearly everything, the others
    /// fill gaps such as ☐ and ✓.
    pub(crate) fn load() -> Result<Self> {
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let windows = |name: &str| format!("{windows}\\Fonts\\{name}");
        let places = [
            (windows("msjh.ttc"), 0),
            (windows("NotoSansTC-VF.ttf"), 0),
            (windows("mingliu.ttc"), 0),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(), 3),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into(), 3),
            ("/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc".into(), 3),
            ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc".into(), 0),
            ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf".into(), 0),
            ("/System/Library/Fonts/PingFang.ttc".into(), 0),
            ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf".into(), 0),
            ("/Library/Fonts/Arial Unicode.ttf".into(), 0),
            ("/System/Library/Fonts/STHeiti Light.ttc".into(), 0),
            (windows("seguisym.ttf"), 0),
            (windows("segoeui.ttf"), 0),
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into(), 0),
        ];
        let faces: Vec<Face> = places.iter().filter_map(|(path, index)| Face::load(path, *index)).collect();
        // Leaving out all Chinese text silently would be worse than no file.
        let chinese = faces.iter().any(|f| ttf_parser::Face::parse(&f.data, f.index).is_ok_and(|p| p.glyph_index('的').is_some()));
        if !chinese { Err(Error::Bad("no_font")) } else { Ok(Self(faces)) }
    }

    /// Split a line into parts that one font can show, with their widths for
    /// a font size of 1. Characters no font has are left out.
    fn split(&self, line: &str) -> Vec<(&Face, String, f32)> {
        let faces: Vec<_> = self.0.iter().filter_map(|f| Some((f, ttf_parser::Face::parse(&f.data, f.index).ok()?))).collect();
        let mut out: Vec<(&Face, String, f32)> = Vec::new();
        for c in line.chars().map(|c| if c.is_whitespace() { ' ' } else { c }) {
            let Some((face, glyph, parsed)) = faces.iter().find_map(|(f, p)| Some((*f, p.glyph_index(c)?, p))) else { continue };
            let width = f32::from(parsed.glyph_hor_advance(glyph).unwrap_or(0)) / f32::from(parsed.units_per_em());
            match out.last_mut() {
                Some(last) if std::ptr::eq(last.0, face) => {
                    last.1.push(c);
                    last.2 += width;
                }
                _ => out.push((face, c.into(), width)),
            }
        }
        out
    }

    /// Break a line into lines of at most this width, for a font size of 1.
    fn wrap(&self, line: &str, most: f32) -> Vec<String> {
        let mut out = vec![String::new()];
        let mut used = 0.0;
        let mut words: Vec<String> = Vec::new();
        let mut before = ' ';
        for c in line.chars().map(|c| if c == '\t' { ' ' } else { c }) {
            // Chinese can break anywhere, other text after a space.
            if before == ' ' && c != ' ' || c >= '\u{2e80}' || before >= '\u{2e80}' || words.is_empty() || words.last().is_some_and(|w| w.len() > 60) {
                words.push(String::new());
            }
            words.last_mut().expect("just added").push(c);
            before = c;
        }
        for word in words {
            let width: f32 = self.split(&word).iter().map(|p| p.2).sum();
            let visible: f32 = self.split(word.trim_end()).iter().map(|p| p.2).sum();
            if used > 0.0 && used + visible > most {
                out.push(String::new());
                used = 0.0;
            }
            out.last_mut().expect("never empty").push_str(&word);
            used += width;
        }
        out
    }

    /// Draw a line of text that fills the width of its area. Without `size`,
    /// the letters also get the height of the area.
    pub(crate) fn draw(&self, surface: &mut Surface, line: &str, area: [f32; 4], size: Option<f32>) {
        let parts = self.split(line);
        let natural: f32 = parts.iter().map(|p| p.2).sum();
        let [left, top, right, bottom] = area;
        let size = size.unwrap_or(bottom - top).max(1.0);
        if natural <= 0.0 || right <= left {
            return;
        }
        let stretch = (right - left) / (natural * size);
        let middle = (top + bottom) / 2.0;
        surface.push_transform(&Transform::from_row(stretch, 0.0, 0.0, 1.0, left, middle + size * 0.36));
        let mut x = 0.0;
        for (face, text, width) in parts {
            surface.draw_text(Point::from_xy(x, 0.0), face.font.clone(), size, &text, false, TextDirection::Auto);
            x += width * size;
        }
        surface.pop();
    }
}

fn pdf(vault: &Vault, pages: &[Page], format: Format) -> Result<Vec<u8>> {
    let fonts = Fonts::load()?;
    let tracer = tracer().build().map_err(failed)?;
    let mut document = Document::new();
    for page in pages {
        if page.typed {
            match &page.ink {
                Some(ink) => ink.typed(&mut document, &fonts, HEIGHT, |name| {
                    let file = page.files.iter().find(|f| f.0 == name)?;
                    on_white(&vault.read_file(&file.1).ok()?.1)
                })?,
                None => typed(vault, &mut document, &fonts, page)?,
            }
            continue;
        }
        let color = match &page.ink {
            Some(ink) if format == Format::Text => ink.plain().picture()?,
            _ => color(vault, page)?,
        };
        let (w, h) = (color.width() as f32, color.height() as f32);
        // What was drawn here needs no tracing.
        let ink = page.ink.as_ref().filter(|_| format == Format::Vector);
        let mut drawing = (format != Format::Scan && ink.is_none()).then(|| Drawing::find(&color));
        let scale = HEIGHT / h;
        let size = Size::from_wh(w * scale, HEIGHT).ok_or_else(|| failed("empty page"))?;
        let mut sheet = document.start_page_with(PageSettings::new(size));
        let mut surface = sheet.surface();
        let places = vault.line_places(page.version)?;
        let on_page = |a: &Area| [a[0] * size.width(), a[1] * HEIGHT, a[2] * size.width(), a[3] * HEIGHT];
        let lines: Vec<(&str, Option<Area>)> = page.text.lines().zip(places).filter(|l| !l.0.trim().is_empty()).collect();

        if format == Format::Text {
            // One size for lines of about the same height looks typed.
            let mut heights: Vec<f32> = lines.iter().filter_map(|l| l.1).map(|a| (a[3] - a[1]) * HEIGHT).collect();
            heights.sort_by(f32::total_cmp);
            let usual = heights.get(heights.len() / 2).copied().unwrap_or(12.0);
            surface.set_fill(Some(fill(rgb::Color::new(0, 0, 0))));
            for (line, area) in lines.iter().filter_map(|l| Some((l.0, l.1?))) {
                let place = on_page(&area);
                let height = place[3] - place[1];
                let line = line.trim_matches(|c: char| c == '|' || c.is_whitespace());
                let expected = fonts.split(line).iter().map(|p| p.2).sum::<f32>() * usual;
                // A drawing may have been taken for this line. Then keep it.
                if height > usual * 1.8 || !(0.5..2.0).contains(&((place[2] - place[0]) / expected)) {
                    continue;
                }
                let size = usual;
                // Not wider than typed text is, so that it isn't stretched.
                let natural: f32 = fonts.split(line).iter().map(|p| p.2).sum::<f32>() * size;
                let right = place[2].min(place[0] + natural);
                fonts.draw(&mut surface, line, [place[0], place[1], right, place[3]], Some(size));
                if let Some(drawing) = &mut drawing {
                    erase(&mut drawing.ink, &area);
                }
            }
            // What has no typed text stays as ink: drawings, but also lines
            // whose place isn't certain. So nothing is missing.
        } else {
            // Hidden under the picture. Lines without a place go to the top.
            surface.set_fill(Some(fill(rgb::Color::new(0, 0, 0))));
            let mut top = 1.0;
            for (line, area) in &lines {
                let place = area.as_ref().map(on_page).unwrap_or_else(|| {
                    top += 4.0;
                    [4.0, top, size.width() - 4.0, top + 3.0]
                });
                fonts.draw(&mut surface, line, place, None);
            }
            surface.set_fill(Some(fill(rgb::Color::new(255, 255, 255))));
            if let Some(path) = rectangle(size.width(), HEIGHT) {
                surface.draw_path(&path);
            }
        }
        if let Some(ink) = ink {
            surface.push_transform(&Transform::from_scale(size.width() / ink.width, HEIGHT / ink.height));
            ink.draw(&mut surface);
            surface.pop();
        } else if let Some(drawing) = &drawing {
            let doc = trace(&tracer, drawing, &color)?;
            surface.push_transform(&Transform::from_scale(scale, scale));
            draw_ink(&mut surface, &doc);
            surface.pop();
        } else {
            let (_, jpeg) = vault.read_file(&vault.version_file(page.version, "color")?)?;
            surface.draw_image(Image::from_jpeg(jpeg.to_vec().into(), true).map_err(failed)?, size);
        }
        surface.finish();
        sheet.finish();
    }
    document.finish().map_err(failed)
}

/// Set a typed note on as many pages as it needs.
fn typed(vault: &Vault, document: &mut Document, fonts: &Fonts, page: &Page) -> Result<()> {
    const EDGE: f32 = 36.0;
    const SIZE: f32 = 10.0;
    let size = Size::from_wh(HEIGHT / 2f32.sqrt(), HEIGHT).ok_or_else(|| failed("empty page"))?;
    let wide = size.width() - 2.0 * EDGE;
    enum Item {
        Line(String, f32),
        Picture(Image, Size),
        Gap,
    }
    let mut items = Vec::new();
    let title = Block::Line(1, heading(page));
    for block in std::iter::once(title).chain(blocks(&page.text)) {
        match block {
            Block::Gap => items.push(Item::Gap),
            Block::Line(level, text) => {
                let size = match level { 1 => 15.0, 2 => 13.0, 3..=6 => 11.5, _ => SIZE };
                items.extend(fonts.wrap(&text, wide / size).into_iter().map(|line| Item::Line(line, size)));
                if level > 0 {
                    items.push(Item::Gap);
                }
            }
            Block::Picture(name) => {
                let file = page.files.iter().find(|f| f.0 == name);
                let picture = file.and_then(|f| on_white(&vault.read_file(&f.1).ok()?.1));
                let Some(picture) = picture else {
                    items.push(Item::Line(format!("[{name}]"), SIZE));
                    continue;
                };
                let (w, h) = (picture.width() as f32, picture.height() as f32);
                let scale = (wide / w).min(HEIGHT * 0.6 / h).min(0.75);
                let jpeg = crate::imaging::jpeg(&picture.into(), 88);
                let size = Size::from_wh(w * scale, h * scale).ok_or_else(|| failed("empty picture"))?;
                items.push(Item::Picture(Image::from_jpeg(jpeg.into(), true).map_err(failed)?, size));
            }
        }
    }
    let height = |item: &Item| match item {
        Item::Line(_, size) => size * 1.45,
        Item::Picture(_, size) => size.height() + 8.0,
        Item::Gap => 6.0,
    };
    let mut items = items.into_iter().peekable();
    while items.peek().is_some() {
        let mut sheet = document.start_page_with(PageSettings::new(size));
        let mut surface = sheet.surface();
        surface.set_fill(Some(fill(rgb::Color::new(0, 0, 0))));
        let mut top = EDGE;
        while let Some(item) = items.next_if(|item| top == EDGE || top + height(item) <= HEIGHT - EDGE) {
            let tall = height(&item);
            match item {
                Item::Line(line, size) => {
                    let natural: f32 = fonts.split(&line).iter().map(|p| p.2).sum::<f32>() * size;
                    fonts.draw(&mut surface, &line, [EDGE, top, EDGE + natural, top + tall], Some(size));
                }
                Item::Picture(picture, size) => {
                    surface.push_transform(&Transform::from_translate(EDGE, top));
                    surface.draw_image(picture, size);
                    surface.pop();
                }
                Item::Gap => {}
            }
            top += tall;
        }
        surface.finish();
        sheet.finish();
    }
    Ok(())
}

/// Any picture of a note, without its transparent parts.
pub(crate) fn on_white(bytes: &[u8]) -> Option<RgbImage> {
    // Phones store photos lying on their side, and which way is up.
    let mut decoder = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    let up = decoder.orientation().ok()?;
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(up);
    let picture = picture.into_rgba8();
    Some(RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, a] = picture.get_pixel(x, y).0;
        image::Rgb([r, g, b].map(|c| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8))
    }))
}

fn erase(ink: &mut GrayImage, area: &Area) {
    let (w, h) = (ink.width() as f32, ink.height() as f32);
    let edge = h * 0.002;
    let x = ((area[0] * w - edge).max(0.0) as u32)..((area[2] * w + edge).min(w) as u32);
    let y = ((area[1] * h - edge).max(0.0) as u32)..((area[3] * h + edge).min(h) as u32);
    for y in y {
        for x in x.clone() {
            ink.put_pixel(x, y, image::Luma([255]));
        }
    }
}

// ---- text files ----

fn heading(page: &Page) -> String {
    [&*page.label, &*page.digest.title].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn markdown(pages: &[Page]) -> String {
    let mut out = String::new();
    let mut notebook = "";
    for page in pages {
        if page.notebook != notebook {
            notebook = &page.notebook;
            out += &format!("# {}\n\n", escape(notebook));
        }
        let heading = heading(page);
        out += &format!("## {}\n\n", if heading.is_empty() { "–".into() } else { escape(&heading) });
        if !page.digest.summary.is_empty() {
            out += &format!("> {}\n\n", escape(&page.digest.summary));
        }
        out += &body(page);
        if !page.digest.keywords.is_empty() {
            out += &format!("*{}*\n\n", escape(&page.digest.keywords.join(", ")));
        }
    }
    out
}

/// The text and the to-dos.
pub(crate) fn body(page: &Page) -> String {
    if page.typed {
        // Markdown already, with its to-dos. One file has no pictures.
        let text = replace_pictures(&page.text, |alt, name| Some(format!("\\[{}\\]", if alt.is_empty() { name } else { alt })));
        let drawn = if page.files.iter().any(|f| is_sheet(&f.0)) { "\n\n\\[✎\\]" } else { "" };
        return format!("{}{drawn}\n\n", text.trim_end());
    }
    let mut out = String::new();
    for block in page.text.split("\n\n").filter(|b| !b.trim().is_empty()) {
        // Two spaces keep the line breaks of the page.
        let lines: Vec<String> = block.lines().filter(|l| !l.trim().is_empty()).map(escape).collect();
        out += &format!("{}\n\n", lines.join("  \n"));
    }
    if !page.digest.todos.is_empty() {
        for todo in &page.digest.todos {
            out += &format!("- [ ] {}\n", escape(todo));
        }
        out.push('\n');
    }
    out
}

/// Written signs must not become formatting, also not in Obsidian: `#tag`,
/// `$math$`, `==mark==` and `%%hidden%%`.
pub(crate) fn escape(line: &str) -> String {
    let line = line.trim();
    let mut out = String::with_capacity(line.len());
    for (i, c) in line.char_indices() {
        let start = line[..i].chars().all(|c| c.is_ascii_digit());
        let special = matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '|' | '~' | '#' | '$')
            || matches!(c, '=' | '%') && (line[..i].ends_with(c) || line[i + 1..].starts_with(c))
            || i == 0 && matches!(c, '>' | '-' | '+' | '=')
            || i > 0 && start && matches!(c, '.' | ')');
        if special {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn docx(pages: &[Page]) -> Result<Vec<u8>> {
    let mut body = String::new();
    let mut paragraph = |style: &str, text: &str| {
        // Characters that XML forbids would make the file unreadable.
        let text: String = text.chars().filter(|&c| c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}')).collect();
        let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        body += &format!(r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#);
    };
    let mut notebook = "";
    for page in pages {
        if page.notebook != notebook {
            notebook = &page.notebook;
            paragraph("Heading1", notebook);
        }
        paragraph("Heading2", &heading(page));
        if !page.digest.summary.is_empty() {
            paragraph("Summary", &page.digest.summary);
        }
        if page.typed {
            for block in blocks(&page.text) {
                match block {
                    Block::Line(0, line) => paragraph("Normal", &line),
                    Block::Line(_, line) => paragraph("Heading2", &line),
                    Block::Picture(name) => paragraph("Normal", &format!("[{name}]")),
                    Block::Gap => paragraph("Normal", ""),
                }
            }
            if page.ink.is_some() {
                paragraph("Normal", "[✎]");
            }
            continue;
        }
        for line in page.text.lines() {
            paragraph("Normal", line);
        }
        if !page.digest.todos.is_empty() {
            paragraph("Normal", "");
            for todo in &page.digest.todos {
                paragraph("Normal", &format!("☐ {todo}"));
            }
        }
    }
    let main = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let head = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
    let style = |id: &str, name: &str, extra: &str| format!(r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>{extra}</w:style>"#);
    let files = [
        ("[Content_Types].xml", format!(r#"{head}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#)),
        ("_rels/.rels", format!(r#"{head}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#)),
        ("word/_rels/document.xml.rels", format!(r#"{head}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#)),
        ("word/document.xml", format!(r#"{head}<w:document xmlns:w="{main}"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1300" w:right="1300" w:bottom="1300" w:left="1300" w:header="700" w:footer="700" w:gutter="0"/></w:sectPr></w:body></w:document>"#)),
        ("word/styles.xml", format!(
            r#"{head}<w:styles xmlns:w="{main}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Microsoft JhengHei" w:cs="Calibri"/><w:sz w:val="22"/><w:lang w:val="en-US" w:eastAsia="zh-TW"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:pPr><w:spacing w:after="40"/></w:pPr></w:style>{}{}{}</w:styles>"#,
            style("Heading1", "heading 1", r#"<w:pPr><w:keepNext/><w:spacing w:before="360" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="36"/></w:rPr>"#),
            style("Heading2", "heading 2", r#"<w:pPr><w:keepNext/><w:spacing w:before="320" w:after="80"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="26"/></w:rPr>"#),
            style("Summary", "Summary", r#"<w:pPr><w:spacing w:after="160"/></w:pPr><w:rPr><w:i/><w:color w:val="555555"/></w:rPr>"#),
        )),
    ];
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(name, SimpleFileOptions::default()).map_err(failed)?;
        zip.write_all(text.as_bytes())?;
    }
    Ok(zip.finish().map_err(failed)?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_keeps_what_is_written() {
        let page = Page {
            version: 1,
            label: "A01-2".into(),
            notebook: "A01 Garden".into(),
            text: "# 5 *big*\n- [ ] 買紙\n\n1. a_b".into(),
            digest: Digest { title: "Shelf".into(), todos: vec!["買紙".into()], ..Digest::default() },
            created: String::new(),
            picture: String::new(),
            waiting: false,
            typed: false,
            files: Vec::new(),
            ink: None,
        };
        let text = markdown(&[page]);
        assert_eq!(text, "# A01 Garden\n\n## A01-2 · Shelf\n\n\\# 5 \\*big\\*  \n\\- \\[ \\] 買紙\n\n1\\. a\\_b\n\n- [ ] 買紙\n\n");
    }
}
