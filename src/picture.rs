//! Picture files as darkness, by the same rules as the standalone app (`app/src/lib/picture.ts`):
//! what is see-through or white counts as light.

use std::f64::consts::{PI, TAU};
use std::io::{BufReader, Cursor};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// Text in an SVG is not drawn: its font is not here.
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

/// `as_drawn`: small flaws of a regular picture stay.
pub(crate) fn read(bytes: &[u8], as_drawn: bool) -> Result<Read, String> {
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
    darkness(w, h, &px, as_drawn).ok_or_else(|| {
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

/// How high a picture file is for its width, without reading all of it. Its empty border still counts.
pub(crate) fn tallness(bytes: &[u8]) -> Option<f64> {
    let (w, h) = if is_svg(bytes) {
        let size = usvg::Tree::from_data(bytes, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?.size();
        (f64::from(size.width()), f64::from(size.height()))
    } else {
        let (w, h) = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
        (f64::from(w), f64::from(h))
    };
    Some((h / w).clamp(0.02, 50.0))
}

/// The font a text is written in, and a second one for letters it lacks.
struct Fonts {
    all: [usvg::FontData; 2],
    /// Neither of them has some letter.
    lacks: AtomicBool,
}

impl usvg::FontResolver for Fonts {
    fn select_font(&self, _: &usvg::Font) -> Option<usvg::FontKey> {
        Some(usvg::FontKey(0))
    }

    fn select_fallback(&self, _: char, _: &usvg::Font, used: &[usvg::FontKey]) -> Option<usvg::FontKey> {
        let next = usvg::FontKey(1);
        if used.contains(&next) {
            self.lacks.store(true, Ordering::Relaxed);
            return None;
        }
        Some(next)
    }

    fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        self.all.get(key.0 as usize).cloned()
    }
}

/// A font file we can write with: TTF or OTF, not the packed kinds made for web pages.
pub(crate) fn check_font(bytes: &[u8]) -> Result<(), String> {
    if bytes.starts_with(b"wOF") {
        return Err(tr(
            "WOFF-Schriften gehen hier nicht. Nimm dieselbe Schrift als TTF oder OTF.",
            "WOFF fonts do not work here. Use the same font as TTF or OTF.",
        )
        .into());
    }
    if [&[0, 1, 0, 0][..], b"OTTO", b"true", b"ttcf"].iter().any(|k| bytes.starts_with(k)) {
        return Ok(());
    }
    Err(tr(
        "Diese Schrift lässt sich nicht lesen. Ist es eine TTF- oder OTF-Datei?",
        "This font could not be read. Is it a TTF or OTF file?",
    )
    .into())
}

/// A text as a picture, its lines one below the other.
pub(crate) fn write(text: &str, font: Vec<u8>, spare: &'static [u8]) -> Result<Read, String> {
    check_font(&font)?;
    let nothing =
        || tr("Diese Schrift hat keine Buchstaben für den Text.", "This font has no letters for this text.").to_owned();
    let clean = |l: &str| -> String {
        l.trim()
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
            .map(|c| match c {
                '&' => "&amp;".into(),
                '<' => "&lt;".into(),
                c => c.to_string(),
            })
            .collect()
    };
    let lines: String =
        text.trim().lines().enumerate().map(|(i, l)| format!("<text y='{}'>{}</text>", i * 125, clean(l))).collect();
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><g font-size='100' text-anchor='middle'>{lines}</g></svg>"
    );
    let fonts =
        Fonts { all: [usvg::FontData::new(font, 0), usvg::FontData::new(spare, 0)], lacks: AtomicBool::new(false) };
    let resolvers = usvg::Resolvers { font: &fonts, ..usvg::Resolvers::default() };
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &resolvers).map_err(|e| e.to_string())?;
    let b = tree.root().abs_stroke_bounding_box().filter(|b| b.width() > 0.0 && b.height() > 0.0);
    let b = b.ok_or_else(nothing)?;
    const BORDER: f32 = 4.0;
    let k = (3.0f32).min((MOST as f32 - 2.0 * BORDER) / b.width().max(b.height()));
    let side = |v: f32| (v * k + 2.0 * BORDER).ceil() as u32;
    let mut map = tiny_skia::Pixmap::new(side(b.width()), side(b.height())).ok_or_else(nothing)?;
    let place = tiny_skia::Transform::from_row(k, 0.0, 0.0, k, BORDER - b.x() * k, BORDER - b.y() * k);
    resvg::render(&tree, place, &mut map.as_mut());
    let data: Vec<u8> = map.pixels().iter().map(|p| p.alpha()).collect();
    let read = trimmed(map.width() as usize, map.height() as usize, &data, true).ok_or_else(nothing)?;
    Ok(Read { uneven: false, em: f64::from(k) * 100.0, lacks: fonts.lacks.load(Ordering::Relaxed), ..read })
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
fn darkness(w: usize, h: usize, px: &[u8], as_drawn: bool) -> Option<Read> {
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
    trimmed(w, h, &data, as_drawn)
}

/// A picture file as the engine takes it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Read {
    pub picture: Picture,
    /// It repeats round its middle, with small flaws that can be evened out.
    pub uneven: bool,
    /// Of a text: the height of its letters in pixels, and whether some are missing.
    pub em: f64,
    pub lacks: bool,
}

impl Read {
    /// How high it is for its width.
    pub(crate) fn tall(&self) -> f64 {
        self.picture.h as f64 / self.picture.w as f64
    }
}

struct Ink<'a> {
    w: usize,
    h: usize,
    data: &'a [u8],
}

impl Ink<'_> {
    fn at(&self, x: i64, y: i64) -> u8 {
        let inside = (0..self.w as i64).contains(&x) && (0..self.h as i64).contains(&y);
        if inside { self.data[y as usize * self.w + x as usize] } else { 0 }
    }
}

/// Left, top, right, bottom; the last two are inside.
type Frame = [i64; 4];

struct Regular {
    mid: [f64; 2],
    /// How often it looks the same in one turn.
    turns: u32,
    /// An axis it can be mirrored at, if there is one.
    axis: Option<f64>,
}

/// How a star, a flower or a mandala repeats itself round its middle, also one that is a little uneven.
fn regular(p: &Ink, [x0, y0, x1, y1]: Frame) -> Option<Regular> {
    let dark = |x: i64, y: i64| p.at(x, y) > 127;
    // Every so many pixels is enough to tell; an odd step does not fall in with a pattern.
    let step = (((x1 - x0) * (y1 - y0)) as f64 / 40000.0).round().max(1.0) as usize | 1;
    let all = || (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| (x, y)));
    let at: Vec<(i64, i64)> = all().step_by(step).collect();
    let (sx, sy, n) = all().filter(|&(x, y)| dark(x, y)).fold((0, 0, 0), |(sx, sy, n), (x, y)| (sx + x, sy + y, n + 1));
    if n == 0 {
        return None;
    }
    let mid = [sx as f64 / f64::from(n), sy as f64 / f64::from(n)];
    let far = ((x1 - x0) as f64 * 0.015).round().max(1.0);
    let mut round = vec![(0, 0)];
    for r in [far, far / 2.0] {
        round.extend((0..8).map(|i| {
            let (s, c) = (f64::from(i) * PI / 4.0).sin_cos();
            ((r * c).round() as i64, (r * s).round() as i64)
        }));
    }
    const SAME: f64 = 0.004;
    let most = at.len() as f64 * SAME * 4.0;
    // Share of light and dark that finds none of its own nearby, turned by `a` and mirrored if `m` is -1.
    let off = |a: f64, m: f64| {
        let (s, c) = a.sin_cos();
        let mut bad = 0.0;
        for &(x, y) in &at {
            let (dx, dy) = (x as f64 - mid[0], (y as f64 - mid[1]) * m);
            let u = (mid[0] + dx * c - dy * s).round() as i64;
            let v = (mid[1] + dx * s + dy * c).round() as i64;
            let own = dark(x, y);
            if round.iter().all(|&(i, j)| dark(u + i, v + j) != own) {
                bad += 1.0;
                if bad > most {
                    break;
                }
            }
        }
        bad / at.len() as f64
    };
    let (turns, turn) = (3..=12).rev().map(|n| (n, TAU / f64::from(n))).find(|&(_, turn)| {
        // What fits just as well half way between is a circle, or so fine that anything fits.
        off(turn, 1.0) <= SAME && off(turn / 2.0, 1.0) >= SAME * 4.0
    })?;
    // Upright if it can be, else the middle of the angles that will do.
    let fits = |a: &f64| off(*a, -1.0) <= SAME;
    let axis = if fits(&PI) {
        Some(PI)
    } else {
        let good: Vec<f64> = (0..48).map(|i| f64::from(i) * turn / 48.0).filter(fits).collect();
        good.get(good.len() / 2).copied()
    };
    Some(Regular { mid, turns, axis })
}

/// Every point as most of its counterparts round the middle are: a hand-drawn star gets even points.
/// The middle then lies on a pixel.
fn evened(p: &Ink, r: &Regular) -> Vec<u8> {
    let maps: Vec<[f64; 3]> = (0..r.turns)
        .map(|k| TAU * f64::from(k) / f64::from(r.turns))
        .flat_map(|a| [Some((a, 1.0)), r.axis.map(|b| (a + b, -1.0))])
        .flatten()
        .map(|(a, m)| [a.sin(), a.cos(), m])
        .collect();
    let (cx, cy) = (r.mid[0].round(), r.mid[1].round());
    let mut seen = vec![0u8; maps.len()];
    let mut out = Vec::with_capacity(p.data.len());
    for y in 0..p.h {
        for x in 0..p.w {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            for (to, [s, c, m]) in seen.iter_mut().zip(&maps) {
                let (u, v) = (r.mid[0] + dx * c - dy * m * s, r.mid[1] + dx * s + dy * m * c);
                let (i, j) = (u.floor(), v.floor());
                let (a, b) = (u - i, v - j);
                let ink = |di: i64, dj: i64| f64::from(p.at(i as i64 + di, j as i64 + dj));
                let (top, low) = (ink(0, 0) * (1.0 - a) + ink(1, 0) * a, ink(0, 1) * (1.0 - a) + ink(1, 1) * a);
                *to = (top * (1.0 - b) + low * b).round() as u8;
            }
            seen.sort_unstable();
            let n = seen.len();
            out.push((u16::from(seen[(n - 1) / 2]) + u16::from(seen[n / 2])).div_ceil(2) as u8);
        }
    }
    out
}

/// Share of the dark that may change. More, and the drawing is meant to be uneven.
const MENDED: f64 = 0.08;

/// Without the empty border, so size and middle are the drawing's own.
fn trimmed(w: usize, h: usize, data: &[u8], as_drawn: bool) -> Option<Read> {
    let p = Ink { w, h, data };
    let [mut x0, mut y0, mut x1, mut y1] = [w as i64, h as i64, -1, -1];
    for i in (0..w * h).filter(|&i| data[i] > 100) {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        (x0, x1) = (x0.min(x), x1.max(x));
        (y0, y1) = (y0.min(y), y1.max(y));
    }
    if x1 < 0 {
        return None;
    }
    let (mut even, mut uneven) = (None, false);
    // A star's middle is not that of its frame: where a picture looks the same when turned, the
    // frame grows until it is, so the star sits right on the lamp.
    if let Some(r) = regular(&p, [x0, y0, x1, y1]) {
        let mended = evened(&p, &r);
        let dark: f64 = data.iter().map(|&v| f64::from(v)).sum();
        let changed: f64 = data.iter().zip(&mended).map(|(&a, &b)| f64::from(a.abs_diff(b))).sum();
        uneven = changed < dark * MENDED;
        let mut mid = r.mid;
        if uneven && !as_drawn {
            (even, mid) = (Some(mended), mid.map(f64::round));
        }
        let wide = (mid[0] - x0 as f64).max(x1 as f64 - mid[0]);
        let high = (mid[1] - y0 as f64).max(y1 as f64 - mid[1]);
        (x0, x1) = ((mid[0] - wide).floor() as i64 - 1, (mid[0] + wide).ceil() as i64 + 1);
        (y0, y1) = ((mid[1] - high).floor() as i64 - 1, (mid[1] + high).ceil() as i64 + 1);
    } else {
        // One pixel of border keeps the outline's soft edge.
        (x0, y0) = ((x0 - 1).max(0), (y0 - 1).max(0));
        (x1, y1) = ((x1 + 1).min(w as i64 - 1), (y1 + 1).min(h as i64 - 1));
    }
    let p = Ink { data: even.as_deref().unwrap_or(data), ..p };
    let cut: Vec<u8> = (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| (x, y))).map(|(x, y)| p.at(x, y)).collect();
    let picture = Picture::from_bytes((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize, &cut)?;
    Some(Read { picture, uneven, em: 0.0, lacks: false })
}

/// The darkness of a picture file, kept beside it: a panel has two seconds, a large photo needs more.
fn kept(path: &Path, as_drawn: bool) -> std::path::PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(if as_drawn { ".drawn" } else { ".even" });
    p.into()
}

pub(crate) fn read_kept(path: &Path, as_drawn: bool) -> Option<Read> {
    let bytes = std::fs::read(kept(path, as_drawn)).ok()?;
    let (head, body) = bytes.split_at_checked(9)?;
    let n = |i: usize| head[i..i + 4].try_into().map(u32::from_le_bytes).ok();
    let picture = Picture::from_bytes(n(0)? as usize, n(4)? as usize, body)?;
    Some(Read { picture, uneven: head[8] == 1, em: 0.0, lacks: false })
}

pub(crate) fn keep(path: &Path, as_drawn: bool, r: &Read) {
    let p = &r.picture;
    let head = [p.w as u32, p.h as u32].into_iter().flat_map(u32::to_le_bytes).chain([u8::from(r.uneven)]);
    // Only a cache: a tool may not write here and works without it.
    let _ = std::fs::write(kept(path, as_drawn), head.chain(p.to_bytes()).collect::<Vec<u8>>());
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
