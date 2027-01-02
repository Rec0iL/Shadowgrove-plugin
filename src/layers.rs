//! Several pictures on one lamp, by the same rules as the standalone app (`compose` in
//! `app/src/lib/picture.ts`): they become one picture before the engine sees them.

use std::f64::consts::{PI, TAU};

use serde::{Deserialize, Serialize};
use shadowgrove_core::shade::{DISC_PLAY, RIM};
use shadowgrove_core::spec::{Layout, Mode, Placement};
use shadowgrove_core::{Picture, Spec};

use crate::project::Source;

/// As many as one lamp takes.
pub(crate) const MOST: usize = 12;
/// Longest side of several pictures as one: for the parts, and while something is dragged.
pub(crate) const FINE: f64 = 1800.0;
pub(crate) const QUICK: f64 = 700.0;

/// What a picture does with those behind it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Joins {
    #[default]
    Adds,
    Lights,
    Cuts,
    Either,
    Covers,
}

impl Joins {
    pub(crate) const ALL: [(Joins, &str); 5] = [
        (Joins::Adds, "adds"),
        (Joins::Lights, "lights"),
        (Joins::Cuts, "cuts"),
        (Joins::Either, "either"),
        (Joins::Covers, "covers"),
    ];

    pub(crate) fn id(self) -> &'static str {
        Joins::ALL.iter().find(|j| j.0 == self).map_or("adds", |j| j.1)
    }
}

/// The engine's placement and, as in the app's files, what the picture does with those behind it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Spot {
    #[serde(flatten)]
    pub on: Placement,
    #[serde(default)]
    pub joins: Joins,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Layer {
    pub source: Source,
    #[serde(default)]
    pub placement: Spot,
}

/// The pictures beside the one being worked on, which is the spec's placement and a source.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Pile {
    /// Of the one being worked on.
    pub joins: Joins,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<Layer>,
    /// How many of the others lie below it.
    pub below: usize,
}

impl Pile {
    /// All of them, the lowest first.
    pub(crate) fn all(&self, placement: &Placement, source: &Source) -> Vec<Layer> {
        let here = Layer { source: source.clone(), placement: Spot { on: placement.clone(), joins: self.joins } };
        let mut all = self.others.clone();
        all.insert(self.below.min(all.len()), here);
        all
    }

    /// The one at `at` to work on, and the rest.
    pub(crate) fn split(mut all: Vec<Layer>, at: usize) -> (Layer, Pile) {
        let here = all.remove(at);
        let pile = Pile { joins: here.placement.joins, others: all, below: at };
        (here, pile)
    }
}

/// What the pictures have to know of the lamp.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ground {
    /// Where a ring starts, and the free middle that the lamp itself covers.
    pub inner: f64,
    pub middle: f64,
    pub ceiling: bool,
    /// How far light reaches, at most.
    pub reach: f64,
}

impl Ground {
    /// `s` must be sanitized.
    pub(crate) fn of(s: &Spec) -> Ground {
        let (led, far) = (s.led_height, s.furthest());
        if s.mode == Mode::Ceiling {
            let k = (s.ceiling - led) / (s.disc_height - led);
            let inner = (s.nearest() - DISC_PLAY - RIM) * k;
            return Ground { inner, middle: far, ceiling: true, reach: far * k };
        }
        let high = (led * s.reach).max(s.strip() + 2.0);
        let out = far * led / (led - high);
        // A corner's walls come towards the viewer, and the LED lights only what is before it.
        let reach = if s.cornered() { out * s.seen(led, 0.0)[0] / led } else { out };
        Ground { inner: s.seen(far * led / (led - s.strip()), 0.0)[0], middle: far, ceiling: false, reach }
    }
}

/// Several pictures as one, as they lie on the wall. The first is the ground; what it leaves around
/// it stays as it says, except where a further one lies: darkness around the picture is around all
/// of them. Each further one joins what is behind it in its own way. At most `most` pixels long.
pub(crate) fn compose(layers: &[(&Picture, &Spot)], g: Ground, most: f64) -> (Picture, Placement) {
    let ring = |p: &Placement| p.layout == Layout::Ring;
    // Left, bottom, right, top of each on the wall.
    let boxes: Vec<[f64; 4]> = layers
        .iter()
        .map(|(ink, Spot { on: p, .. })| {
            if ring(p) {
                let r = if g.ceiling { g.inner * 1.05 } else { g.inner + p.ring_height };
                return [-r, -r, r, r];
            }
            let (s, c) = p.rotation.to_radians().sin_cos();
            let (w, h) = (p.width / 2.0, p.width / 2.0 * ink.h as f64 / ink.w as f64);
            let (x, y) = (w * c.abs() + h * s.abs(), w * s.abs() + h * c.abs());
            [p.x - x, p.y - y, p.x + x, p.y + y]
        })
        .collect();
    // Nobody sees what is far out of the light: it would only cost sharpness.
    let far = g.reach * 2.5;
    let low = |k: usize| boxes.iter().map(|b| b[k]).fold(f64::MAX, f64::min).max(-far);
    let high = |k: usize| boxes.iter().map(|b| b[k]).fold(f64::MIN, f64::max).min(far);
    let (l, b, r, t) = (low(0), low(1), high(2), high(3));
    let (wide, tall) = ((r - l).max(20.0), (t - b).max(20.0));
    let fine = |&(ink, Spot { on: p, .. }): &(&Picture, &Spot)| {
        let w = ink.w as f64;
        if ring(p) {
            let mid = g.inner + if g.ceiling { 0.0 } else { p.ring_height / 2.0 };
            w * f64::from(p.ring_repeat) / (TAU * mid)
        } else {
            w / p.width
        }
    };
    let k = layers.iter().map(fine).fold(0.0, f64::max).min((most - 8.0) / wide.max(tall));
    // A border of a few pixels: what lies round the picture begins inside it.
    let (w, h) = ((wide * k).ceil() as usize + 8, (tall * k).ceil() as usize + 8);
    let (mx, my) = ((l + r) / 2.0, (b + t) / 2.0);
    let ground = &layers[0].1.on;
    let dark = f64::from(u8::from(ground.surround));
    let mut out = vec![dark as f32; w * h];
    // How much of the darkness at a pixel is only what surrounds the pictures.
    let mut bare = vec![dark as f32; w * h];
    for (no, (&(ink, Spot { on: p, joins }), edge)) in layers.iter().zip(&boxes).enumerate() {
        let ring = ring(p);
        let data = ink.prepared(&Placement { invert: false, surround: ground.surround, ..p.clone() }).ink;
        let (iw, ih) = (ink.w as i64, ink.h as i64);
        let (fw, fh) = (iw as f64, ih as f64);
        let swap = |v: f64| if p.invert { 1.0 - v } else { v };
        // Of a pixel that may lie outside.
        let at = |mut i: i64, mut j: i64| {
            if ring {
                i = i.rem_euclid(iw);
            }
            if no > 0 {
                // Else there would be a line of light round it in the dark.
                (i, j) = (i.clamp(0, iw - 1), j.clamp(0, ih - 1));
            }
            if i < 0 || j < 0 || i >= iw || j >= ih { dark } else { swap(f64::from(data[(j * iw + i) as usize])) }
        };
        let a = p.rotation.to_radians();
        let (s, c) = (a.sin() * fw / p.width, a.cos() * fw / p.width);
        let span = |lo: f64, hi: f64, n: usize| {
            (lo.floor() as i64 - 1).max(0) as usize..((hi.ceil() as i64 + 1).clamp(0, n as i64) as usize)
        };
        let (hw, hh) = (w as f64 / 2.0, h as f64 / 2.0);
        for row in span(hh - (edge[3] - my) * k, hh - (edge[1] - my) * k, h) {
            let y = my + (hh - row as f64 - 0.5) / k;
            for col in span((edge[0] - mx) * k + hw, (edge[2] - mx) * k + hw, w) {
                let x = mx + (col as f64 + 0.5 - hw) / k;
                // How much of this picture's own frame is here.
                let mut own = 1.0;
                let mut solid = false;
                let (u, v);
                if ring {
                    let mut r = x.hypot(y);
                    if !g.ceiling && r < g.middle {
                        continue;
                    }
                    if g.ceiling {
                        r = (2.0 * g.inner - r).max(0.0);
                    }
                    let o = (r - g.inner) / p.ring_height;
                    if o > 1.0 {
                        own = 0.0;
                    }
                    solid = o <= 0.0;
                    let turn = ((if g.ceiling { -x } else { x }).atan2(y) + a) / TAU * f64::from(p.ring_repeat);
                    (u, v) = (turn.rem_euclid(1.0) * fw, ((1.0 - o) * fh).min(fh - 0.5));
                } else {
                    let (dx, dy) = (x - p.x, y - p.y);
                    let (px, py) = (dx * c + dy * s, dx * s - dy * c);
                    if ink.round > 0.0 {
                        own = (ink.round + 0.5 - px.hypot(py)).clamp(0.0, 1.0);
                    }
                    (u, v) = (px + fw / 2.0, py + fh / 2.0);
                    if u < 0.0 || v < 0.0 || u > fw || v > fh {
                        own = 0.0;
                    }
                }
                if own == 0.0 && no > 0 {
                    continue;
                }
                let mut d = 1.0;
                if !solid {
                    let (i, j) = ((u - 0.5).floor(), (v - 0.5).floor());
                    let (px, py) = (u - 0.5 - i, v - 0.5 - j);
                    let (i, j) = (i as i64, j as i64);
                    let (top, low) =
                        (at(i, j) * (1.0 - px) + at(i + 1, j) * px, at(i, j + 1) * (1.0 - px) + at(i + 1, j + 1) * px);
                    d = top * (1.0 - py) + low * py;
                    if ink.round > 0.0 && !ring && no == 0 {
                        d = dark + (d - dark) * own;
                    }
                }
                let i = row * w + col;
                if no == 0 {
                    out[i] = d as f32;
                    bare[i] = (dark * (1.0 - own)) as f32;
                    continue;
                }
                let (was, free) = (f64::from(out[i]), f64::from(bare[i]));
                let rest = free * (1.0 - own);
                bare[i] = rest as f32;
                out[i] = match joins {
                    Joins::Covers => was + (d - was) * own,
                    Joins::Lights => was.min(1.0 - (1.0 - d) * own),
                    // Darkness around counts here: otherwise letters turn over where the picture behind them ends.
                    Joins::Either => (was - d * own).abs(),
                    Joins::Cuts => was.min(1.0 - d * own),
                    Joins::Adds => (was - free).max(d * own) + rest,
                } as f32;
            }
        }
    }
    let placement = Placement {
        layout: Layout::Flat,
        x: mx,
        y: my,
        width: w as f64 / k,
        rotation: 0.0,
        invert: false,
        threshold: 0.5,
        smooth: 0.0,
        ..ground.clone()
    };
    (Picture { w, h, ink: out, round: 0.0 }, placement)
}

/// Where one more picture goes, `tall` times as high as wide: above the lamp, where it can be seen and
/// reached, or on the next side of it that is free.
pub(crate) fn free_spot(s: &Spec, all: &[Layer], tall: f64) -> Placement {
    const ROUND: [[f64; 2]; 8] =
        [[0.0, 1.0], [0.0, -1.0], [1.0, 0.0], [-1.0, 0.0], [1.0, 1.0], [-1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]];
    let inner = Ground::of(s).inner;
    let width = (inner * 2.2).min(inner * 1.4 / tall).round().max(20.0);
    let height = width * tall;
    let round =
        ROUND.map(|[x, y]| [(x * (inner * 1.15 + width / 2.0)).round(), (y * (inner * 1.15 + height / 2.0)).round()]);
    let mut spots = round.to_vec();
    if s.mode == Mode::Ceiling {
        spots.insert(0, [0.0; 2]);
    }
    let taken = |[x, y]: &[f64; 2]| {
        all.iter().map(|l| &l.placement.on).any(|p| (p.x - x).abs() < width / 2.0 && (p.y - y).abs() < height / 2.0)
    };
    let [x, y] = *spots.iter().find(|p| !taken(p)).unwrap_or(&spots[0]);
    Placement { x, y, width, ..Placement::default() }
}

/// Whether a point of the wall lies in a picture's frame; `tall`: its height for its width.
pub(crate) fn holds(p: &Placement, tall: f64, inner: f64, [x, y]: [f64; 2]) -> bool {
    if p.layout == Layout::Ring {
        return (inner..inner + p.ring_height).contains(&x.hypot(y));
    }
    let (s, c) = p.rotation.to_radians().sin_cos();
    let (dx, dy) = (x - p.x, y - p.y);
    (dx * c + dy * s).abs() <= p.width / 2.0 && (dy * c - dx * s).abs() <= p.width / 2.0 * tall
}

/// The corners of a flat picture's frame.
pub(crate) fn frame(p: &Placement, tall: f64) -> [[f64; 2]; 4] {
    let (w, h) = (p.width / 2.0, p.width / 2.0 * tall);
    let turn = p.rotation * PI / 180.0;
    [[-w, -h], [w, -h], [w, h], [-w, h]]
        .map(|[u, v]| [p.x + u * turn.cos() - v * turn.sin(), p.y + u * turn.sin() + v * turn.cos()])
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use serde_json::Value;

    use super::*;

    #[test]
    fn pictures_mix_as_in_the_app() {
        // Written by scripts/mixing.mjs with the app's own code.
        let cases: Vec<Value> = serde_json::from_str(include_str!("../assets/mixing.json")).unwrap();
        assert!(cases.len() >= 15);
        for (no, c) in cases.iter().enumerate() {
            let n = |v: &Value| v.as_f64().unwrap();
            let layers: Vec<(Picture, Spot)> = c["layers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| {
                    let [w, h] = [0, 1].map(|k| l[0][k].as_u64().unwrap() as usize);
                    let ink = (0..w * h).map(|i| {
                        let (x, y) = (i % w, i / w);
                        if (x / 15 + y / 10) % 2 == 1 { 1.0 } else { (x * 120 / w) as f32 / 255.0 }
                    });
                    let picture = Picture { w, h, ink: ink.collect(), round: n(&l[0][2]) };
                    (picture, serde_json::from_value(l[1].clone()).unwrap())
                })
                .collect();
            let g = &c["ground"];
            let ground = Ground {
                inner: n(&g["inner"]),
                middle: n(&g["middle"]),
                ceiling: g["ceiling"] == true,
                reach: n(&g["reach"]),
            };
            let (pic, p) = compose(&layers.iter().map(|(a, b)| (a, b)).collect::<Vec<_>>(), ground, 400.0);
            assert_eq!([pic.w, pic.h], [&c["w"], &c["h"]].map(|v| v.as_u64().unwrap() as usize), "case {no}");
            for (is, was) in [(p.x, &c["x"]), (p.y, &c["y"]), (p.width, &c["width"])] {
                assert!((is - n(was)).abs() < 1e-6, "case {no}: {is} {was}");
            }
            assert_eq!(p.surround, c["surround"] == true);
            let app = base64::engine::general_purpose::STANDARD.decode(c["data"].as_str().unwrap()).unwrap();
            let off: Vec<_> = pic
                .ink
                .iter()
                .step_by(53)
                .zip(&app)
                .map(|(a, b)| (f64::from(*a) * 255.0 - f64::from(*b)).abs())
                .collect();
            assert_eq!(off.len(), app.len());
            // The app rounds down at every step.
            let bad = off.iter().filter(|v| **v > 4.0).count();
            assert!(bad * 500 <= off.len(), "case {no}: {bad} of {} differ", off.len());
        }
    }
}
