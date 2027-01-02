//! Meshes and facts for the panel. Working out a lamp takes longer than the two seconds a panel
//! call has, so a job does it and leaves files in `/data/preview`; the panel only reads them.

use std::path::{Path, PathBuf};

use meshgrove_plugin_api::MeshData;
use serde::{Deserialize, Serialize};
use shadowgrove_core::{Group, Part, Spec, TriMesh, base, build_shade};

use crate::host::Ctx;
use crate::lang::tr;
use crate::layers;
use crate::project::{Project, Source, hash};
use crate::wall::{self, Scene};

/// Previews kept, so coming back to an earlier state needs no new job.
const KEEP: usize = 6;
/// Raster of a preview, rougher than what is printed.
const CELL: f64 = 0.4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Row {
    pub name: String,
    pub file: String,
    pub count: u32,
    pub size: [f64; 3],
    pub fits: bool,
    /// If printed solid, PLA.
    pub grams: f64,
    /// Changes with the picture: the shade, and a cover that shows it too.
    pub shade: bool,
}

impl Row {
    pub(crate) fn of(p: &Part, bed: [f64; 3]) -> Row {
        let size = p.size();
        Row {
            name: p.name.clone(),
            file: p.file.clone(),
            count: p.count,
            size,
            fits: Part::fits(size, bed),
            grams: p.mesh.volume() * 1.24e-3,
            shade: p.group == Group::Shade,
        }
    }
}

/// What the job leaves besides the meshes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Facts {
    pub parts: Vec<Row>,
    pub bridges: usize,
    /// Of the bridges: those that only share the weight.
    pub braces: usize,
    /// Heavy pieces still held by too little.
    pub weak: usize,
    pub loose: usize,
    pub behind_base: f64,
    pub out_of_reach: f64,
    pub dead_zone: Vec<[f64; 2]>,
    pub reach: Vec<[f64; 2]>,
    /// The picture file has text that was left out.
    pub text: bool,
    /// A text has letters that its font lacks.
    #[serde(default)]
    pub lacks: bool,
    /// The lamp's box in the 3D view.
    pub bounds: [[f64; 3]; 2],
}

/// A lamp worked out: every part, and what there is to say about it.
pub(crate) struct Lamp {
    pub spec: Spec,
    pub parts: Vec<Part>,
    pub facts: Facts,
}

impl Lamp {
    /// The parts to print; loose bits are only shown.
    pub(crate) fn real(&self) -> impl Iterator<Item = &Part> {
        self.parts.iter().filter(|p| p.group != Group::Loose)
    }
}

pub(crate) fn lamp(p: &Project, cell: Option<f64>) -> Result<Lamp, String> {
    let step = |f: f32, what: &str| {
        crate::host::progress(f, what);
        if crate::host::cancelled() { Err(tr("Abgebrochen", "Cancelled").to_owned()) } else { Ok(()) }
    };
    step(0.05, tr("Bild", "picture"))?;
    let (spec, read) = p.whole(layers::FINE)?;
    let picture = &read.picture;
    let spec = Spec { cell: cell.unwrap_or(p.spec.cell), ..spec };
    step(0.15, tr("Sockel", "base"))?;
    let mut parts = base::build(&spec, picture);
    step(0.35, tr("Schirm", "shade"))?;
    let (shade, r) = build_shade(&spec, picture);
    parts.extend(shade);
    let (lo, hi) = parts.iter().map(|p| p.mesh.bbox()).fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), (a, b)| {
        (std::array::from_fn(|k| lo[k].min(a[k])), std::array::from_fn(|k| hi[k].max(b[k])))
    });
    let (a, b) = (wall::upright(spec.mode, lo), wall::upright(spec.mode, hi));
    let facts = Facts {
        bounds: [std::array::from_fn(|k| a[k].min(b[k])), std::array::from_fn(|k| a[k].max(b[k]))],
        parts: parts
            .iter()
            .filter(|p| p.group != Group::Loose)
            .map(|p| {
                let row = Row::of(p, spec.bed);
                let pictured = spec.pictured_cover() && p.file.starts_with("cover")
                    || spec.pictured_cap() && p.file.starts_with("cap");
                Row { shade: row.shade || pictured, ..row }
            })
            .collect(),
        bridges: r.bridges.len(),
        braces: r.braces,
        weak: r.weak,
        loose: r.loose,
        behind_base: r.behind_base,
        out_of_reach: r.out_of_reach,
        dead_zone: r.dead_zone,
        reach: r.reach,
        text: p.all().iter().any(|l| {
            matches!(l.source, Source::Image { .. })
                && l.source.bytes().ok().flatten().is_some_and(|b| crate::picture::has_text(&b))
        }),
        lacks: read.lacks,
    };
    Ok(Lamp { spec, parts, facts })
}

/// A hash over what the preview depends on.
pub(crate) fn key(p: &Project) -> String {
    // Which of the pictures is being worked on makes no difference.
    let all = p.all();
    let spec = Spec { placement: all[0].placement.on.clone(), ..p.spec.clone() };
    let geometry = serde_json::to_string(&(spec, all)).unwrap_or_default();
    format!("{:016x}", hash(&(geometry, env!("CARGO_PKG_VERSION"))))
}

fn file(dir: &Path, key: &str, what: &str) -> PathBuf {
    dir.join(format!("{key}-{what}.bin"))
}

fn facts_file(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.json"))
}

pub(crate) fn ready(dir: &Path, key: &str) -> bool {
    facts_file(dir, key).exists()
}

/// The job: the lamp on its wall, the lamp alone and every part as printed.
pub(crate) fn compute(p: &Project, key: &str, ctx: &Ctx) -> Result<Facts, String> {
    let dir = &ctx.preview_dir();
    let l = lamp(p, Some(CELL))?;
    crate::host::progress(0.7, tr("Schatten", "shadow"));
    let sheets = wall::sheets(&l.spec, &l.facts.reach, &l.parts);
    let err = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(dir).map_err(err)?;
    let mut scene = Scene::default();
    scene.lamp(&l.spec, &l.parts);
    save_scene(dir, key, "lamp", &scene).map_err(err)?;
    scene.walls(&l.spec, &sheets);
    save_scene(dir, key, "room", &scene).map_err(err)?;
    for (i, p) in l.real().enumerate() {
        let m = p.printed();
        let positions = m.positions.iter().flatten().map(|&v| v as f32).collect();
        save(&file(dir, key, &i.to_string()), &MeshData { positions, indices: flat(&m) }).map_err(err)?;
    }
    // The facts last: they say the preview is complete.
    let text = serde_json::to_vec(&l.facts).map_err(|e| e.to_string())?;
    std::fs::write(facts_file(dir, key), text).map_err(err)?;
    prune(dir, key);
    Ok(l.facts)
}

fn flat(m: &TriMesh) -> Vec<u32> {
    m.triangles.iter().flatten().copied().collect()
}

fn save_scene(dir: &Path, key: &str, what: &str, s: &Scene) -> std::io::Result<()> {
    let classes = MeshData { positions: Vec::new(), indices: s.classes.clone() };
    save(&file(dir, key, &format!("{what}-colours")), &classes)?;
    save(&file(dir, key, what), &MeshData { positions: s.positions.clone(), indices: s.indices.clone() })
}

/// Positions and indices, little-endian, behind their counts.
fn save(path: &Path, m: &MeshData) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(8 + (m.positions.len() + m.indices.len()) * 4);
    bytes.extend((m.positions.len() as u32).to_le_bytes());
    bytes.extend((m.indices.len() as u32).to_le_bytes());
    bytes.extend(m.positions.iter().flat_map(|v| v.to_le_bytes()));
    bytes.extend(m.indices.iter().flat_map(|i| i.to_le_bytes()));
    std::fs::write(path, bytes)
}

/// `what`: "room", "lamp", either with "-colours", or a part's number.
pub(crate) fn read(dir: &Path, key: &str, what: &str) -> Option<MeshData> {
    let bytes = std::fs::read(file(dir, key, what)).ok()?;
    let words = bytes.as_chunks::<4>().0;
    let (head, rest) = words.split_at_checked(2)?;
    let positions = u32::from_le_bytes(head[0]) as usize;
    let (pos, idx) = rest.split_at_checked(positions)?;
    Some(MeshData {
        positions: pos.iter().map(|b| f32::from_le_bytes(*b)).collect(),
        indices: idx.iter().map(|b| u32::from_le_bytes(*b)).collect(),
    })
}

pub(crate) fn facts(dir: &Path, key: &str) -> Option<Facts> {
    serde_json::from_slice(&std::fs::read(facts_file(dir, key)).ok()?).ok()
}

/// Deletes all but the newest previews; `keep` always stays.
fn prune(dir: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    let mut done: Vec<_> = files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p.file_stem()?.to_string_lossy().into_owned())))
        .collect();
    done.sort_by_key(|d| std::cmp::Reverse(d.0));
    let old: Vec<String> = done.into_iter().skip(KEEP).map(|(_, k)| k).filter(|k| k != keep).collect();
    for f in files {
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        if old.iter().any(|k| name.starts_with(k.as_str())) {
            let _ = std::fs::remove_file(&f);
        }
    }
}
