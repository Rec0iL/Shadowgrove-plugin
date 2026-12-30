//! Picture files as darkness, by the same rules as the standalone app (`app/src/lib/picture.ts`):
//! what is see-through or white counts as light.

use std::io::{BufReader, Cursor};
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Limits, imageops::FilterType};
use resvg::{tiny_skia, usvg};
use shadowgrove_core::Picture;

use crate::lang::tr;

/// Longest side the engine gets; finer detail is below what the shade can hold.
const MOST: u32 = 1200;
/// A picture file larger than this is not opened.
pub(crate) const MAX_BYTES: usize = 25_000_000;

/// File name extensions the panel asks for.
pub(crate) const EXTENSIONS: [&str; 5] = ["svg", "png", "jpg", "jpeg", "webp"];

pub(crate) fn is_svg(bytes: &[u8]) -> bool {
    // Gzip: an SVGZ.
    bytes.starts_with(&[0x1f, 0x8b]) || (image::guess_format(bytes).is_err() && contains(bytes, b"<svg"))
}

/// Text in an SVG is not drawn: a plugin sees no fonts.
pub(crate) fn has_text(bytes: &[u8]) -> bool {
    is_svg(bytes) && contains(bytes, b"<text")
}

fn contains(bytes: &[u8], what: &[u8]) -> bool {
    bytes.windows(what.len()).any(|w| w == what)
}

/// For a data URL.
pub(crate) fn mime(bytes: &[u8]) -> &'static str {
    if is_svg(bytes) {
        return "image/svg+xml";
    }
    image::guess_format(bytes).map_or("image/png", |f| f.to_mime_type())
}

pub(crate) fn read(bytes: &[u8]) -> Result<Picture, String> {
    if bytes.len() > MAX_BYTES {
        return Err(tr(
            "Diese Datei ist größer als 25 MB. Nimm eine kleinere.",
            "This file is larger than 25 MB. Try a smaller one.",
        )
        .into());
    }
    let drawn = if is_svg(bytes) { draw_svg(bytes) } else { read_pixels(bytes) };
    let (w, h, px) = drawn.ok_or_else(|| {
        tr(
            "Dieses Bild lässt sich nicht lesen. Ist die Datei beschädigt? Es gehen SVG, PNG, JPG und WebP.",
            "This picture could not be read. Is the file damaged? SVG, PNG, JPG and WebP work.",
        )
        .to_owned()
    })?;
    darkness(w, h, &px).ok_or_else(|| {
        if has_text(bytes) {
            tr(
                "Dieses SVG besteht nur aus Text. Wandle ihn im Zeichenprogramm in Pfade um.",
                "This SVG is only text. Convert it to paths in your drawing program.",
            )
        } else {
            tr(
                "Dieses Bild hat keine dunklen Stellen, die einen Schatten geben.",
                "This picture has no dark areas to make a shadow from.",
            )
        }
        .into()
    })
}

/// Width, height and RGBA, not premultiplied.
type Pixels = (usize, usize, Vec<u8>);

fn draw_svg(bytes: &[u8]) -> Option<Pixels> {
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let k = MOST as f32 / tree.size().width().max(tree.size().height());
    let side = |v: f32| ((v * k).round() as u32).clamp(1, MOST);
    let mut map = tiny_skia::Pixmap::new(side(tree.size().width()), side(tree.size().height()))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut map.as_mut());
    let px = map.pixels().iter().map(|p| p.demultiply()).flat_map(|c| [c.red(), c.green(), c.blue(), c.alpha()]);
    Some((map.width() as usize, map.height() as usize, px.collect()))
}

fn read_pixels(bytes: &[u8]) -> Option<Pixels> {
    let mut reader = ImageReader::new(BufReader::new(Cursor::new(bytes))).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(400_000_000);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    // Phones store which way up a photo is beside the pixels.
    let turned = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    if img.width().max(img.height()) > MOST {
        img = img.resize(MOST, MOST, FilterType::Triangle);
    }
    if let Some(t) = turned {
        img.apply_orientation(t);
    }
    let img = img.into_rgba8();
    Some((img.width() as usize, img.height() as usize, img.into_raw()))
}

/// None when nothing in it is dark.
fn darkness(w: usize, h: usize, px: &[u8]) -> Option<Picture> {
    let (mut clear, mut solid, mut light) = (0usize, 0usize, 0.0f64);
    let mut data: Vec<u8> = px
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| {
            let luma = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
            if a < 128 {
                clear += 1;
            } else {
                solid += 1;
                light += luma;
            }
            (f64::from(a) / 255.0 * (255.0 - luma)).round() as u8
        })
        .collect();
    // A light drawing on nothing is meant as a silhouette, whatever its colour.
    if clear as f64 > data.len() as f64 * 0.02 && solid > 0 && light / solid as f64 > 150.0 {
        data = px.iter().skip(3).step_by(4).copied().collect();
    }
    trimmed(w, h, &data)
}

/// Without the empty border, so size and middle are the drawing's own.
fn trimmed(w: usize, h: usize, data: &[u8]) -> Option<Picture> {
    let dark = (0..w * h).filter(|&i| data[i] > 100);
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for i in dark {
        (x0, x1) = (x0.min(i % w), x1.max(i % w));
        (y0, y1) = (y0.min(i / w), y1.max(i / w));
    }
    if x0 == w {
        return None;
    }
    // One pixel of border keeps the outline's soft edge.
    (x0, y0) = (x0.saturating_sub(1), y0.saturating_sub(1));
    (x1, y1) = ((x1 + 1).min(w - 1), (y1 + 1).min(h - 1));
    let rows: Vec<u8> = (y0..=y1).flat_map(|y| &data[y * w + x0..=y * w + x1]).copied().collect();
    Picture::from_bytes(x1 - x0 + 1, y1 - y0 + 1, &rows)
}

/// The darkness of a picture file, kept beside it: a panel has two seconds, a large photo needs more.
pub(crate) fn kept(path: &Path) -> std::path::PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".ink");
    p.into()
}

pub(crate) fn read_kept(path: &Path) -> Option<Picture> {
    let bytes = std::fs::read(kept(path)).ok()?;
    let (head, body) = bytes.split_at_checked(8)?;
    let n = |i: usize| head[i..i + 4].try_into().map(u32::from_le_bytes).ok();
    Picture::from_bytes(n(0)? as usize, n(4)? as usize, body)
}

pub(crate) fn keep(path: &Path, p: &Picture) {
    let head = [p.w as u32, p.h as u32].into_iter().flat_map(u32::to_le_bytes);
    // Only a cache: a tool may not write here and works without it.
    let _ = std::fs::write(kept(path), head.chain(p.to_bytes()).collect::<Vec<u8>>());
}

pub(crate) fn png(w: usize, h: usize, rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let coder = image::codecs::png::PngEncoder::new(&mut out);
    coder.write_image(rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8).expect("a buffer of this size");
    out
}

/// A tile for the panel: the picture as its shadow on a lit wall.
pub(crate) fn tile(p: &Picture, w: usize, h: usize) -> Vec<u8> {
    const WALL: [f64; 3] = [244.0, 211.0, 154.0];
    const SHADOW: [f64; 3] = [38.0, 33.0, 46.0];
    let margin = 8.0;
    let k = ((w as f64 - 2.0 * margin) / p.w as f64).min((h as f64 - 2.0 * margin) / p.h as f64);
    let at = |x: f64, y: f64| {
        let (x, y) = (x.floor(), y.floor());
        if x < 0.0 || y < 0.0 || x >= p.w as f64 || y >= p.h as f64 {
            0.0
        } else {
            f64::from(p.ink[y as usize * p.w + x as usize])
        }
    };
    let mut rgb = Vec::with_capacity(w * h * 3);
    const N: usize = 4;
    for y in 0..h {
        for x in 0..w {
            let ink: f64 = (0..N * N)
                .map(|i| {
                    let sub = |v: usize| (v as f64 + 0.5) / N as f64;
                    let px = (x as f64 + sub(i % N) - w as f64 / 2.0) / k + p.w as f64 / 2.0;
                    let py = (y as f64 + sub(i / N) - h as f64 / 2.0) / k + p.h as f64 / 2.0;
                    at(px, py)
                })
                .sum::<f64>()
                / (N * N) as f64;
            // The light fades towards the corners, as a lamp's does.
            let r = ((x as f64 / w as f64 - 0.5).powi(2) + (y as f64 / h as f64 - 0.5).powi(2)) * 1.3;
            rgb.extend((0..3).map(|c| ((WALL[c] * (1.0 - r)) * (1.0 - ink) + SHADOW[c] * ink).round() as u8));
        }
    }
    png(w, h, &rgb)
}
