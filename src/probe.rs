//! `inkognize probe`: measures code reading on a folder of photos.
//!
//! The right answer comes from the file name: `A01-12.jpg`, `A01-12 dark.jpg`,
//! `none 3.jpg` for a page without a code. Spreads: `A01-12+A01-13.jpg`.

use std::{fs, path::Path, time::Instant};

use crate::{
    book::Cut,
    imaging::{self, Corner, Quad},
    reader::Ollama,
};

pub fn run(folder: &Path, ollama: &Ollama, save: Option<&Path>) -> Result<(), String> {
    let result = measure(folder, ollama, save);
    let _ = ollama.unload();
    result
}

fn measure(folder: &Path, ollama: &Ollama, save: Option<&Path>) -> Result<(), String> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .map_err(|e| e.to_string())?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| ["jpg", "jpeg", "png", "webp"].contains(&&*e.to_string_lossy().to_lowercase())))
        .collect();
    files.sort();
    let (mut coded, mut clear_right, mut clear_wrong, mut unclear, mut none_right, mut plain) = (0, 0, 0, 0, 0, 0);
    for file in &files {
        let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let label = name.split(' ').next().unwrap_or_default();
        let expected: Vec<Option<String>> = label
            .split('+')
            .map(|c| (!c.eq_ignore_ascii_case("none")).then(|| c.to_uppercase()))
            .collect();
        let start = Instant::now();
        let photo = imaging::decode(&fs::read(file).map_err(|e| e.to_string())?)?;
        let found = imaging::find_page(&photo);
        let quad = found.unwrap_or(Quad::FULL);
        let sides: Vec<(Cut, Vec<Corner>)> = if expected.len() == 2 {
            let found = imaging::find_spread(&photo, found.as_ref()).map(|f| f.0);
            let [l, r] = found.unwrap_or_else(|| imaging::split_spread(&photo, &quad).map(Cut::from));
            vec![(l, vec![Corner::Left]), (r, vec![Corner::Right])]
        } else {
            vec![(quad.into(), vec![Corner::Left, Corner::Right])]
        };
        for (i, ((cut, corners), expected)) in sides.iter().zip(&expected).enumerate() {
            let page = imaging::page(&photo, &cut.quad, cut.bend.as_ref());
            let image_ms = start.elapsed().as_millis();
            let read = ollama.read_code(&page, corners).map_err(|e| format!("Ollama: {e:?}"))?;
            let look = imaging::paper_look(&page, &cut.quad, found.is_some());
            let verdict = match expected {
                Some(code) => {
                    coded += 1;
                    if !read.clear {
                        unclear += 1;
                        "asks"
                    } else if read.codes[0] == *code {
                        clear_right += 1;
                        "right"
                    } else {
                        clear_wrong += 1;
                        "WRONG"
                    }
                }
                None => {
                    plain += 1;
                    if read.clear {
                        "WRONG"
                    } else {
                        none_right += 1;
                        "right"
                    }
                }
            };
            println!(
                "{verdict:5} {name} [{i}] read={:?} box={} page={} ruling={:?} aspect={:?} images={image_ms}ms total={}ms",
                read.codes, read.boxed, found.is_some(), look.ruling, look.aspect, start.elapsed().as_millis()
            );
            if let Some(dir) = save {
                let cleaned = imaging::clean(&page);
                let write = |suffix: &str, bytes: Vec<u8>| fs::write(dir.join(format!("{name}-{i}-{suffix}.jpg")), bytes);
                write("color", imaging::jpeg(&cleaned.color.into(), 88)).map_err(|e| e.to_string())?;
                write("contrast", imaging::jpeg(&cleaned.contrast.into(), 88)).map_err(|e| e.to_string())?;
                for b in imaging::find_boxes(&page, corners) {
                    write("tight", b.tight).map_err(|e| e.to_string())?;
                    write("wide", b.wide).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    println!("\nPages with a code: {coded}. Clear and right: {clear_right}. Would ask: {unclear}. Clear but wrong: {clear_wrong}.");
    println!("Pages without a code: {plain}. Correctly seen as having none: {none_right}.");
    Ok(())
}
