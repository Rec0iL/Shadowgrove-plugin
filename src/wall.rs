//! What the lamp will look like: its shadow, worked out from the finished parts, on the wall it
//! hangs on (or beside, or under). Every triangle is thrown from many points of the glowing LED
//! onto the wall and the results are averaged, which gives the true soft edges.

use shadowgrove_core::spec::{Layout, Mode};
use shadowgrove_core::{Group, Part, Spec};

type V = [f64; 3];

/// How many points of the glowing part of the LED throw light.
const RAYS: usize = 24;
/// Cells along the longer side of a wall.
const CELLS: f64 = 400.0;
/// Steps of brightness; the classes after them are the lamp's own colours.
pub(crate) const STEPS: u32 = 96;

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A lit wall as seen from the room, with how bright each cell is (rows from below).
pub(crate) struct Sheet {
    origin: V,
    right: V,
    up: V,
    /// From the light to the wall.
    ahead: V,
    lo: [f64; 2],
    cell: f64,
    pub w: usize,
    pub h: usize,
    pub bright: Vec<f32>,
}

impl Sheet {
    fn new(origin: V, right: V, ahead: V, lo: [f64; 2], hi: [f64; 2], cell: f64) -> Sheet {
        let n = |k: usize| ((hi[k] - lo[k]) / cell).round().max(1.0) as usize;
        Sheet { origin, right, up: [0.0, 1.0, 0.0], ahead, lo, cell, w: n(0), h: n(1), bright: Vec::new() }
    }

    pub(crate) fn point(&self, i: f64, j: f64) -> V {
        let (a, b) = (self.lo[0] + i * self.cell, self.lo[1] + j * self.cell);
        std::array::from_fn(|k| self.origin[k] + self.right[k] * a + self.up[k] * b)
    }

    /// `looks`: which way along z the LED looks.
    fn light(&mut self, led: V, glow: f64, looks: f64, blockers: &[[V; 3]]) {
        let mut hits = vec![0u8; self.w * self.h];
        let mut last = vec![0u8; self.w * self.h];
        for ray in 0..RAYS {
            // A sequence that covers the small ball evenly.
            let t = |k: f64| (0.5 + ray as f64 * k).fract();
            let z = 1.0 - 2.0 * t(0.754_877_666_2);
            let a = std::f64::consts::TAU * t(0.569_840_290_9);
            let q = (1.0 - z * z).sqrt();
            let from: V = std::array::from_fn(|k| led[k] + glow * [q * a.cos(), q * a.sin(), z][k]);
            for t in blockers {
                self.throw(from, t, ray as u8 + 1, &mut hits, &mut last);
            }
        }
        let near = dot(sub(self.origin, led), self.ahead);
        self.bright = (0..self.w * self.h)
            .map(|i| {
                let ray = sub(self.point((i % self.w) as f64 + 0.5, (i / self.w) as f64 + 0.5), led);
                let d2 = dot(ray, ray);
                let falls = dot(ray, self.ahead).max(0.0) / (d2 * d2.sqrt()) * near * near;
                // An LED throws next to nothing behind itself: that is where a corner's walls end up.
                let ahead = ((looks * ray[2] / d2.sqrt() + 0.2) / 0.3).clamp(0.0, 1.0);
                let falls = falls * ahead * ahead * (3.0 - 2.0 * ahead);
                // The eye gets used to the dark: a square root keeps the far parts readable.
                let seen = 1.0 - f64::from(hits[i]) / RAYS as f64;
                ((1.0 - (-2.3 * falls.sqrt()).exp()) * (seen * 0.95 + 0.05)) as f32
            })
            .collect();
    }

    /// Darkens the cells whose middle lies in the triangle's shadow.
    fn throw(&self, from: V, t: &[V; 3], ray: u8, hits: &mut [u8], last: &mut [u8]) {
        // Nearer to the light's own plane than this a shadow runs off to infinity.
        const NEAR: f64 = 0.3;
        let far = dot(sub(self.origin, from), self.ahead);
        let base = sub(from, self.origin);
        let rel = t.map(|p| sub(p, from));
        let depth = rel.map(|r| dot(r, self.ahead));
        if depth.iter().all(|&w| w < NEAR) {
            return;
        }
        let mut poly = [[0.0f64; 2]; 4];
        let mut n = 0;
        let mut land = |r: V, w: f64| {
            let at = |axis: V, lo: f64| (dot(base, axis) + dot(r, axis) * far / w - lo) / self.cell - 0.5;
            poly[n] = [at(self.right, self.lo[0]), at(self.up, self.lo[1])];
            n += 1;
        };
        for i in 0..3 {
            let j = (i + 1) % 3;
            if depth[i] >= NEAR {
                land(rel[i], depth[i]);
            }
            if (depth[i] >= NEAR) != (depth[j] >= NEAR) {
                let k = (NEAR - depth[i]) / (depth[j] - depth[i]);
                land(std::array::from_fn(|c| rel[i][c] + (rel[j][c] - rel[i][c]) * k), NEAR);
            }
        }
        let poly = &poly[..n];
        let range = |lo: f64, hi: f64, n: usize| {
            // A hair more, so no light leaks between neighbours.
            let (a, b) = ((lo - 1e-6).ceil().max(0.0), (hi + 1e-6).floor().min(n as f64 - 1.0));
            if a <= b { a as usize..b as usize + 1 } else { 0..0 }
        };
        let (lo, hi) = poly.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p[1]), hi.max(p[1])));
        for y in range(lo, hi, self.h) {
            let at = (y as f64).clamp(lo, hi);
            let (mut x0, mut x1) = (f64::MAX, f64::MIN);
            for i in 0..n {
                let (p, q) = (poly[i], poly[(i + 1) % n]);
                if at < p[1].min(q[1]) || at > p[1].max(q[1]) {
                    continue;
                }
                let k = if p[1] == q[1] { 0.0 } else { (at - p[1]) / (q[1] - p[1]) };
                let x = p[0] + (q[0] - p[0]) * k;
                (x0, x1) = (x0.min(x), x1.max(x));
                if p[1] == q[1] {
                    (x0, x1) = (x0.min(q[0]), x1.max(q[0]));
                }
            }
            for x in range(x0, x1, self.w) {
                let i = y * self.w + x;
                if last[i] != ray {
                    last[i] = ray;
                    hits[i] += 1;
                }
            }
        }
    }
}

/// The walls the lamp lights, left to right as one sees them.
pub(crate) fn sheets(s: &Spec, reach: &[[f64; 2]], parts: &[Part]) -> Vec<Sheet> {
    let mut far = reach.iter().map(|p| p[0].hypot(p[1])).fold(300.0, f64::max) * 1.04;
    let p = &s.placement;
    if p.layout == Layout::Flat {
        // The picture and a rim round it say more than the whole lit wall.
        far = far.min((p.x.hypot(p.y) + p.width * 0.75).max(300.0));
    }
    let led = [0.0, 0.0, s.led_height];
    let x = [1.0, 0.0, 0.0];
    let mut out = match s.mode {
        Mode::Wall => vec![Sheet::new([0.0; 3], x, [0.0, 0.0, -1.0], [-far; 2], [far; 2], 2.0 * far / CELLS)],
        Mode::Ceiling => {
            // As seen from below: left and right change places.
            vec![Sheet::new(
                [0.0, 0.0, s.ceiling],
                [-1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [-far; 2],
                [far; 2],
                2.0 * far / CELLS,
            )]
        }
        Mode::Corner => {
            // Each wall as long as the viewer sees `far` to its side.
            let long = s.unseen(far, 0.0)[0] * s.wide();
            let c = std::f64::consts::FRAC_1_SQRT_2;
            let cell = 2.0 * far / CELLS;
            let wall = |way: f64, lo: f64, hi: f64| {
                Sheet::new([0.0; 3], [c, 0.0, way * c], [way * c, 0.0, -c], [lo, -far], [hi, far], cell)
            };
            vec![wall(-1.0, -long, 0.0), wall(1.0, 0.0, long)]
        }
    };
    let blockers: Vec<[V; 3]> = parts.iter().flat_map(|p| p.mesh.corners()).collect();
    for w in &mut out {
        w.light(led, s.led_spot / 2.0, if s.mode == Mode::Ceiling { 1.0 } else { -1.0 }, &blockers);
    }
    out
}

/// Triangles with one colour class each, for Meshgrove's 3D view.
#[derive(Default)]
pub(crate) struct Scene {
    pub positions: Vec<f32>,
    pub indices: Vec<u32>,
    pub classes: Vec<u32>,
}

/// The lamp as it hangs: x right, z up, the wall at the back. A ceiling is tipped to the back too,
/// so one sees it as if lying on the floor.
pub(crate) fn upright(mode: Mode, [x, y, z]: V) -> V {
    if mode == Mode::Ceiling { [-x, z, y] } else { [x, -z, y] }
}

impl Scene {
    pub(crate) fn lamp(&mut self, s: &Spec, parts: &[Part]) {
        for p in parts {
            let first = (self.positions.len() / 3) as u32;
            self.positions.extend(p.mesh.positions.iter().flat_map(|&v| upright(s.mode, v).map(|c| c as f32)));
            self.indices.extend(p.mesh.triangles.iter().flatten().map(|i| first + i));
            let class = match p.group {
                Group::Cover => STEPS + 1,
                Group::Loose => STEPS + 2,
                _ => STEPS,
            };
            self.classes.extend(std::iter::repeat_n(class, p.mesh.triangles.len()));
        }
    }

    pub(crate) fn walls(&mut self, s: &Spec, sheets: &[Sheet]) {
        for w in sheets {
            let first = (self.positions.len() / 3) as u32;
            for j in 0..=w.h {
                for i in 0..=w.w {
                    self.positions.extend(upright(s.mode, w.point(i as f64, j as f64)).map(|c| c as f32));
                }
            }
            for (i, b) in w.bright.iter().enumerate() {
                let a = first + (i / w.w * (w.w + 1) + i % w.w) as u32;
                let up = a + w.w as u32 + 1;
                self.indices.extend([a, a + 1, up + 1, a, up + 1, up]);
                self.classes.extend([class(*b); 2]);
            }
        }
    }
}

fn class(bright: f32) -> u32 {
    ((bright * STEPS as f32) as u32).min(STEPS - 1)
}

/// The colour of a wall at a step of brightness, in the dark with only the lamp on.
fn colour(step: u32) -> [u8; 3] {
    let b = (f64::from(step) + 0.5) / f64::from(STEPS);
    let srgb = |v: f64| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    // Wall times (what is left of the day + the lamp's warm light).
    let c = |wall: f64, day: f64, lamp: f64| (srgb((wall * (day + lamp * b)).min(1.0)) * 255.0).round() as u8;
    [c(0.88, 0.016, 1.12), c(0.84, 0.015, 0.86), c(0.77, 0.022, 0.52)]
}

/// Colours of the classes: the wall from dark to lit, the shade and base, the cover, loose bits.
/// Shown alone the lamp is light, or nothing of it could be made out.
pub(crate) fn palette(alone: bool) -> Vec<String> {
    let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    let lamp = [if alone { "#cfc4b4" } else { "#4a443e" }, "#f2ece0", "#ff5a3c"].map(String::from);
    // Lifted: Meshgrove lights the wall once more, as if it were a thing in a dim room.
    let lift = |c: [u8; 3]| c.map(|v| (255.0 * (f64::from(v) / 255.0).powf(0.6)).round() as u8);
    (0..STEPS).map(|i| hex(lift(colour(i)))).chain(lamp).collect()
}

/// The lit wall as one picture, for the AI. A corner's two are drawn as the viewer sees them.
pub(crate) fn png(s: &Spec, sheets: &[Sheet]) -> Vec<u8> {
    let (w, h) = (sheets[0].h, sheets[0].h);
    let mut rgb = Vec::with_capacity(w * h * 3);
    for j in (0..h).rev() {
        for i in 0..w {
            let first = &sheets[0];
            let at = |i: usize| (i as f64 + 0.5) * first.cell + first.lo[1];
            let [x, y] = s.unseen(at(i), at(j));
            let sheet = if x < 0.0 { first } else { &sheets[sheets.len() - 1] };
            let cell = |v: f64, k: usize, n: usize| (((v - sheet.lo[k]) / sheet.cell) as usize).min(n - 1);
            let (a, b) = (cell(x * s.wide(), 0, sheet.w), cell(y, 1, sheet.h));
            rgb.extend(colour(class(sheet.bright[b * sheet.w + a])));
        }
    }
    crate::picture::png(w, h, &rgb)
}
