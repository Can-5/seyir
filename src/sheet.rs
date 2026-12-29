//! Puts several pictures on one sheet, each with its time in the corner.

use anyhow::Result;
use image::{Rgb, RgbImage, codecs::jpeg::JpegEncoder, imageops};

/// Pictures wider than this are made smaller on the way to the model anyway.
pub const WIDEST: u32 = 1560;
const GAP: u32 = 4;

/// Rows of five bits for the few signs that a time needs.
fn sign(c: char) -> [u8; 7] {
    match c {
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [31, 2, 4, 2, 1, 17, 14],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        ':' => [0, 4, 4, 0, 4, 4, 0],
        '.' => [0, 0, 0, 0, 0, 12, 12],
        's' => [0, 0, 14, 16, 14, 1, 30],
        _ => [0; 7],
    }
}

fn write(to: &mut RgbImage, text: &str, left: u32, top: u32, size: u32) {
    let (w, h) = (text.chars().count() as u32 * 6 * size + size, 9 * size);
    let mut dot = |x: u32, y: u32, c| {
        if x < to.width() && y < to.height() {
            to.put_pixel(x, y, Rgb(c));
        }
    };
    for y in 0..h {
        for x in 0..w {
            dot(left + x, top + y, [0, 0, 0]);
        }
    }
    for (i, c) in text.chars().enumerate() {
        for (row, bits) in sign(c).into_iter().enumerate() {
            for column in (0..5).filter(|b| bits & (16 >> b) != 0) {
                for (dx, dy) in (0..size * size).map(|n| (n % size, n / size)) {
                    let x = left + size + i as u32 * 6 * size + column * size + dx;
                    dot(x, top + size + row as u32 * size + dy, [255, 230, 90]);
                }
            }
        }
    }
}

/// Columns, and the size of one picture, that keep pictures large and the sheet within bounds.
fn layout(n: u32, width: u32, height: u32) -> (u32, u32, u32) {
    let fit = |c: u32| {
        let w = ((WIDEST - GAP * (c - 1)) / c).min(width).max(1);
        (c, w, (w * height / width).max(1))
    };
    let within = |(c, _, h): &(u32, u32, u32)| n.div_ceil(*c) * (h + GAP) <= WIDEST + 2 * GAP;
    (1..=n).map(fit).find(within).unwrap_or_else(|| fit(n.max(1)))
}

pub fn sheet(pictures: &[(String, RgbImage)]) -> Result<Vec<u8>> {
    let Some((_, first)) = pictures.first() else {
        anyhow::bail!("no pictures");
    };
    let n = pictures.len() as u32;
    let (across, w, h) = layout(n, first.width(), first.height());
    let mut to = RgbImage::from_pixel(
        across * (w + GAP) - GAP,
        n.div_ceil(across) * (h + GAP) - GAP,
        Rgb([40, 40, 40]),
    );
    for (i, (label, p)) in pictures.iter().enumerate() {
        let (x, y) = (i as u32 % across * (w + GAP), i as u32 / across * (h + GAP));
        if p.dimensions() == (w, h) {
            imageops::replace(&mut to, p, x.into(), y.into());
        } else {
            let small = imageops::resize(p, w, h, imageops::FilterType::Triangle);
            imageops::replace(&mut to, &small, x.into(), y.into());
        }
        write(&mut to, label, x, y, if w > 500 { 3 } else { 2 });
    }
    jpeg(&to)
}

pub fn jpeg(p: &RgbImage) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 85).encode_image(p)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheets_stay_within_bounds() {
        for n in 1..=36 {
            for (w, h) in [(1280, 720), (640, 1138), (320, 240), (1920, 200), (2, 2)] {
                let (c, w, h) = layout(n, w, h);
                assert!(c * (w + GAP) - GAP <= WIDEST, "{n} {w}x{h}");
                assert!(n.div_ceil(c) * (h + GAP) - GAP <= WIDEST + GAP, "{n} {w}x{h}");
            }
        }
        let p = vec![("0:01.5".into(), RgbImage::new(64, 36)); 3];
        assert!(image::load_from_memory(&sheet(&p).unwrap()).is_ok());
        assert!(sheet(&[]).is_err());
    }
}
