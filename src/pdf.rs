//! Pages of PDF files as pictures.

use std::sync::Arc;

use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::InterpreterSettings,
    hayro_syntax::{LoadPdfError, Pdf},
    render,
    vello_cpu::color::palette::css::WHITE,
};
use image::RgbImage;

use crate::error::{Error, Result};

/// Longer side of a rendered page, about that of a phone photo.
const SIZE: f32 = 3200.0;
const MOST_PAGES: usize = 500;

pub fn is_pdf(bytes: &[u8]) -> bool {
    // Some programs write a few bytes before the header.
    bytes[..bytes.len().min(1024)].windows(5).any(|w| w == b"%PDF-")
}

fn open(bytes: Vec<u8>) -> Result<Pdf> {
    let parse = std::panic::AssertUnwindSafe(|| Pdf::new(Arc::new(bytes)));
    match std::panic::catch_unwind(parse) {
        Ok(Ok(pdf)) => Ok(pdf),
        Ok(Err(LoadPdfError::Decryption(_))) => Err(Error::Bad("pdf_locked")),
        _ => Err(Error::Bad("unsupported_photo")),
    }
}

pub fn count(bytes: Vec<u8>) -> Result<u32> {
    match open(bytes)?.pages().len() {
        0 => Err(Error::Bad("unsupported_photo")),
        n if n > MOST_PAGES => Err(Error::Bad("pdf_long")),
        n => Ok(n as u32),
    }
}

/// Draw one page. The first is number 1.
pub fn page(bytes: Vec<u8>, number: u32) -> Result<RgbImage> {
    let pdf = open(bytes)?;
    let page = pdf.pages().get((number as usize).wrapping_sub(1)).ok_or(Error::NotFound)?;
    let (w, h) = page.render_dimensions();
    let scale = SIZE / w.max(h);
    if !scale.is_finite() || w.min(h) * scale < 1.0 {
        return Err(Error::Bad("unreadable_photo"));
    }
    let settings = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
    let drawn = render(page, &RenderCache::new(), &InterpreterSettings::default(), &RenderSettings::default(), &settings);
    let (w, h) = (u32::from(drawn.width()), u32::from(drawn.height()));
    // The background is solid, so nothing is transparent.
    let rgb = drawn.data_as_u8_slice().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    RgbImage::from_raw(w, h, rgb).ok_or(Error::Bad("unreadable_photo"))
}
