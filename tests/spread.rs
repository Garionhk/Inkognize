//! Open books, drawn as a camera sees them: curved pages, a tilted camera and light from one side.

use image::{Rgb, RgbImage};
use inkognize::imaging::{Quad, find_page, split_spread};

#[derive(Clone, Copy)]
struct Book {
    name: &'static str,
    /// How far the pages rise beside the fold, in page widths.
    bulge: f32,
    /// Darkness in the fold.
    shade: f32,
    /// Direction of the light: -1 from the left, 1 from the right.
    light: f32,
    /// Turned on the table, in radians.
    turn: f32,
    /// Camera moved away from above the book.
    lean: [f32; 2],
    /// A printed line down each page, this far from the fold. 0 is none.
    margin: f32,
    /// Half the width of a thin dark line in the fold.
    crease: f32,
    /// The left page fades by this much towards the fold, and the right one begins bright.
    step: f32,
    table: [f32; 3],
}

const LIGHT: [f32; 3] = [205.0, 200.0, 192.0];

const PLAIN: Book =
    Book { name: "plain", bulge: 0.06, shade: 0.35, light: 0.0, turn: 0.0, lean: [0.0, 0.0], margin: 0.0, crease: 0.0, step: 0.0, table: [95.0, 70.0, 50.0] };

const BOOKS: [Book; 20] = [
    PLAIN,
    Book { name: "flat, faint fold", bulge: 0.01, shade: 0.08, ..PLAIN },
    Book { name: "light from the left", light: -0.8, ..PLAIN },
    Book { name: "light from the right", light: 0.8, ..PLAIN },
    Book { name: "side light, faint fold", light: 0.8, bulge: 0.04, shade: 0.1, ..PLAIN },
    Book { name: "turned", turn: 0.08, ..PLAIN },
    Book { name: "camera to the side", lean: [0.9, 0.0], ..PLAIN },
    Book { name: "camera below", lean: [0.0, 1.0], ..PLAIN },
    Book { name: "camera askew", lean: [0.8, 0.8], turn: -0.06, ..PLAIN },
    Book { name: "margin lines", margin: 0.12, shade: 0.12, bulge: 0.02, ..PLAIN },
    Book { name: "thick book", bulge: 0.12, shade: 0.5, light: 0.4, ..PLAIN },
    Book { name: "light table", table: LIGHT, ..PLAIN },
    Book { name: "turned, light table", turn: 0.07, table: LIGHT, ..PLAIN },
    Book { name: "margin lines close by", margin: 0.06, shade: 0.12, bulge: 0.02, ..PLAIN },
    Book { name: "margin lines, askew", margin: 0.12, shade: 0.2, light: 0.6, lean: [0.8, 0.8], ..PLAIN },
    Book { name: "one page in shadow", step: 0.3, shade: 0.0, bulge: 0.01, ..PLAIN },
    Book { name: "slightly in shadow", step: 0.12, shade: 0.0, bulge: 0.01, turn: 0.04, ..PLAIN },
    Book { name: "shadow, margin lines", step: 0.2, margin: 0.06, shade: 0.05, bulge: 0.02, ..PLAIN },
    Book { name: "only a crease", crease: 0.006, shade: 0.0, bulge: 0.0, ..PLAIN },
    Book { name: "a crease, margin lines", crease: 0.006, margin: 0.12, shade: 0.0, bulge: 0.0, ..PLAIN },
];

const TALL: f32 = 1.4;
const FAR: f32 = 3.4;

impl Book {
    fn height(&self, x: f32) -> f32 {
        let x = x.abs().min(1.0);
        // Rises steeply at the fold and falls slowly to the edge.
        self.bulge * (1.0 - (-x * 9.0).exp()) * (1.0 - x * x) * 1.3
    }

    fn camera(&self, w: f32) -> impl Fn(f32, f32) -> [[f32; 3]; 2] {
        let eye = [self.lean[0], self.lean[1], FAR];
        let long = eye.iter().map(|v| v * v).sum::<f32>().sqrt();
        let back = eye.map(|v| v / long);
        let right = { let l = (back[2] * back[2] + back[0] * back[0]).sqrt(); [back[2] / l, 0.0, -back[0] / l] };
        let down = [
            back[1] * right[2] - back[2] * right[1],
            back[2] * right[0] - back[0] * right[2],
            back[0] * right[1] - back[1] * right[0],
        ];
        let focal = w * 1.35;
        move |px, py| [eye, std::array::from_fn(|i| right[i] * px / focal + down[i] * py / focal - back[i])]
    }

    /// The photo, and where the ends of the fold are in it.
    fn photo(&self) -> (RgbImage, [[f32; 2]; 2]) {
        let (w, h) = (1500u32, 1125u32);
        let ray = self.camera(w as f32);
        let (sin, cos) = self.turn.sin_cos();
        let mut ends = [([0.0; 2], f32::MAX); 2];
        let image = RgbImage::from_fn(w, h, |ix, iy| {
            let [eye, way] = ray(ix as f32 - w as f32 / 2.0, iy as f32 - h as f32 / 2.0);
            let mut z = 0.0;
            let (mut x, mut y) = (0.0, 0.0);
            for _ in 0..12 {
                let t = (z - eye[2]) / way[2];
                let (a, b) = (eye[0] + way[0] * t, eye[1] + way[1] * t);
                (x, y) = (a * cos + b * sin, b * cos - a * sin);
                z = 0.5 * z + 0.5 * self.height(x);
            }
            for (end, side) in ends.iter_mut().zip([-1.0, 1.0]) {
                let off = x.hypot(y - side * TALL / 2.0);
                if off < end.1 {
                    *end = ([ix as f32 / w as f32, iy as f32 / h as f32], off);
                }
            }
            let grain = ((ix * 7919 + iy * 104_729) % 17) as f32 / 4.0;
            if x.abs() > 1.0 || y.abs() > TALL / 2.0 {
                return Rgb(self.table.map(|c| (c + grain) as u8));
            }
            let slope = (self.height(x + 0.01) - self.height(x - 0.01)) / 0.02;
            let facing = (1.0 + slope * -self.light) / (1.0 + slope * slope).sqrt();
            let lit = (0.9 * facing + 0.08 * self.light * x).clamp(0.3, 1.05) * (1.0 - self.shade * (-x.abs() * 22.0).exp());
            let lit = if x < 0.0 { lit * (1.0 - self.step * (x * 5.0).exp()) } else { lit };
            let mut paper = [238.0, 234.0, 222.0];
            let row = (y + TALL / 2.0) / 0.055;
            if row.fract() < 0.05 {
                paper = [180.0, 195.0, 215.0];
            }
            if self.margin > 0.0 && (x.abs() - self.margin).abs() < 0.0035 {
                paper = [215.0, 120.0, 120.0];
            }
            if x.abs() < self.crease {
                paper = [150.0, 146.0, 138.0];
            }
            // Writing, with gaps between the words.
            let word = ((x + 2.0) * 9.0 + row.floor() * 1.7).fract();
            let stroke = ((x + 2.0) * 75.0).fract();
            if x.abs() > 0.15 && x.abs() < 0.9 && row > 2.0 && word > 0.25 && stroke < 0.3 && (0.4..0.85).contains(&row.fract()) {
                paper = [50.0, 50.0, 80.0];
            }
            Rgb(paper.map(|c| (c * lit + grain).clamp(0.0, 255.0) as u8))
        });
        (image, ends.map(|e| e.0))
    }
}

/// The ends of the fold when the photo is saved lying on its side, both ways.
#[test]
fn sideways_photos_are_turned_upright() {
    for book in BOOKS {
        let (photo, fold) = book.photo();
        // The phone turned to the left, then to the right.
        let left = image::imageops::rotate90(&photo);
        let right = image::imageops::rotate270(&photo);
        for (image, upside, to) in [
            (left, false, (|[x, y]: [f32; 2]| [1.0 - y, x]) as fn([f32; 2]) -> [f32; 2]),
            (right, true, |[x, y]| [y, 1.0 - x]),
        ] {
            let [page, _] = split_spread(&image, &find_page(&image).unwrap_or(Quad::FULL));
            let mut ends = fold.map(to);
            // These books are written evenly, so only the usual way can be known.
            if upside {
                ends.reverse();
            }
            let off = [(page.0[1], ends[0]), (page.0[2], ends[1])].map(|(a, b)| (a[1] - b[1]).abs() * 100.0);
            assert!(off.iter().all(|&v| v < 1.0), "{} {upside}: {off:?}", book.name);
        }
    }
}

#[test]
fn writing_tells_which_way_is_up() {
    // A spread with a fold and a few lines at the top left of each page.
    let book = RgbImage::from_fn(1200, 800, |x, y| {
        let shade = 60.0 * (-(x as f32 - 610.0).powi(2) / 400.0).exp();
        let across = x % 600;
        let written = (80..300).contains(&y) && y % 40 < 5 && (70..400).contains(&across);
        Rgb([if written { 40 } else { (230.0 - shade) as u8 }; 3])
    });
    for (image, start) in [(image::imageops::rotate90(&book), [1.0, 0.0]), (image::imageops::rotate270(&book), [0.0, 1.0])] {
        let [left, _] = split_spread(&image, &Quad::FULL);
        assert_eq!(left.0[0], start, "the top left of the book");
    }
}

#[test]
fn the_fold_is_found_in_every_light() {
    let mut worst = 0.0f32;
    for book in BOOKS {
        let (photo, fold) = book.photo();
        if let Ok(folder) = std::env::var("SHOW_SPREADS") {
            photo.save(format!("{folder}/{}.png", book.name)).unwrap();
        }
        let found = find_page(&photo);
        let [left, _] = split_spread(&photo, &found.unwrap_or(Quad::FULL));
        if let Ok(folder) = std::env::var("SHOW_SPREADS") {
            for (quad, side) in split_spread(&photo, &found.unwrap_or(Quad::FULL)).iter().zip(["left", "right"]) {
                inkognize::imaging::clean(&inkognize::imaging::page(&photo, quad)).color.save(format!("{folder}/{} {side}.png", book.name)).unwrap();
            }
        }
        // Sideways error at both ends, in percent of the photo's width.
        let off = [left.0[1][0] - fold[0][0], left.0[2][0] - fold[1][0]].map(|v| v * 100.0);
        println!("{:25} outline {:5} off by {:5.1} {:5.1}", book.name, found.is_some(), off[0], off[1]);
        worst = off.iter().fold(worst, |a, b| a.max(b.abs()));
    }
    assert!(worst < 1.0, "{worst}");
}
