//! What the user made: the lamp, the picture and the name. Its file is the standalone app's
//! (`*.shadowgrove.json`), so either opens what the other saved.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use shadowgrove_core::patterns::{self, Kind, Pattern};
use shadowgrove_core::spec::{Layout, Mode};
use shadowgrove_core::{Picture, Spec};

use crate::host::Ctx;
use crate::lang::tr;
use crate::picture;

/// Raster the printed shade is worked out on.
const FINE: f64 = 0.15;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Source {
    Pattern(Pattern),
    Image {
        name: String,
        /// The file itself, in a project file.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        url: String,
        /// Where the plugin keeps it, while it is worked on.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        path: String,
    },
}

impl Default for Source {
    fn default() -> Self {
        Source::Pattern(Pattern { kind: Kind::Tree, seed: 1, detail: 0.4 })
    }
}

impl Source {
    pub(crate) fn data_url(name: &str, bytes: &[u8]) -> Source {
        let url = format!("data:{};base64,{}", picture::mime(bytes), STANDARD.encode(bytes));
        Source::Image { name: name.into(), url, path: String::new() }
    }

    /// The picture file; none for a pattern.
    pub(crate) fn bytes(&self) -> Result<Option<Vec<u8>>, String> {
        let lost =
            || tr("Die Bilddatei fehlt. Wähle sie neu.", "The picture file is gone. Choose it again.").to_owned();
        match self {
            Source::Pattern(_) => Ok(None),
            Source::Image { url, path, .. } if url.is_empty() => std::fs::read(path).map(Some).map_err(|_| lost()),
            Source::Image { url, .. } => {
                let body = url.strip_prefix("data:image/").and_then(|u| u.split_once(";base64,"));
                body.and_then(|(_, b)| STANDARD.decode(b.trim()).ok()).map(Some).ok_or_else(lost)
            }
        }
    }

    pub(crate) fn load(&self) -> Result<Picture, String> {
        if let Some(p) = self.quick() {
            return Ok(p);
        }
        let p = picture::read(&self.bytes()?.unwrap_or_default())?;
        if let Source::Image { path, .. } = self
            && !path.is_empty()
        {
            picture::keep(Path::new(path), &p);
        }
        Ok(p)
    }

    /// The picture if it takes no time: a pattern, or a file read before.
    pub(crate) fn quick(&self) -> Option<Picture> {
        match self {
            Source::Pattern(p) => Some(patterns::make(&Pattern { detail: p.detail.clamp(0.0, 1.0), ..*p })),
            Source::Image { path, .. } if !path.is_empty() => picture::read_kept(Path::new(path)),
            Source::Image { .. } => None,
        }
    }

    /// A picture that came inside a project, as a file of the plugin's own: the panel's state
    /// stays small and jobs read it.
    pub(crate) fn settled(self, ctx: &Ctx) -> Result<Source, String> {
        let Source::Image { name, url, .. } = &self else { return Ok(self) };
        if url.is_empty() {
            return Ok(self);
        }
        let bytes = self.bytes()?.unwrap_or_default();
        let dir = ctx.data.join("pictures");
        // shortcut: kept for good, clean up once people collect many large ones
        let path = dir.join(format!("{:016x}", hash(&bytes)));
        std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, bytes)).map_err(|e| e.to_string())?;
        Ok(Source::Image { name: name.clone(), url: String::new(), path: path.to_string_lossy().into_owned() })
    }

    pub(crate) fn ring(&self) -> bool {
        matches!(self, Source::Pattern(p) if p.kind.ring())
    }
}

pub(crate) fn hash(v: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

fn app() -> String {
    "shadowgrove".into()
}

fn version() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Project {
    pub app: String,
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub spec: Spec,
    pub source: Source,
}

impl Project {
    pub(crate) fn new(name: &str, spec: &Spec, source: &Source) -> Project {
        let spec = Spec { cell: FINE, ..spec.clone() }.sanitized().0;
        Project { app: app(), version: version(), name: name.trim().into(), spec, source: source.clone() }
    }

    pub(crate) fn parse(text: &str) -> Result<Project, String> {
        let damaged = || {
            tr("Diese Projektdatei ist beschädigt oder zu neu.", "This project file is damaged or too new.").to_owned()
        };
        let p: Project = serde_json::from_str(text).map_err(|_| damaged())?;
        if p.app != app() {
            return Err(tr("Das ist kein Shadowgrove-Projekt.", "This is not a Shadowgrove project.").into());
        }
        // Only this session's own state may name a file; one from outside brings its picture along.
        if matches!(&p.source, Source::Image { path, url, .. } if !path.is_empty() || url.is_empty()) {
            return Err(damaged());
        }
        Ok(Project::new(&p.name, &p.spec, &p.source))
    }

    /// The project file's text, with the picture in it.
    pub(crate) fn file(&self) -> Result<String, String> {
        let source = match (&self.source, self.source.bytes()?) {
            (Source::Image { name, .. }, Some(bytes)) => Source::data_url(name, &bytes),
            _ => self.source.clone(),
        };
        serde_json::to_string(&Project { source, ..self.clone() }).map_err(|e| e.to_string())
    }

    /// The name, or one from the picture.
    pub(crate) fn title(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        match &self.source {
            Source::Pattern(p) => tf_lamp(kind_name(p.kind)),
            Source::Image { name, .. } => tf_lamp(name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem)),
        }
    }
}

fn tf_lamp(of: &str) -> String {
    crate::lang::tf!("Lampe {}", "Lamp {}", of)
}

pub(crate) const KINDS: [Kind; 8] =
    [Kind::Tree, Kind::Mandala, Kind::Stars, Kind::Cells, Kind::Leaves, Kind::Skyline, Kind::Forest, Kind::Mountains];

pub(crate) fn kind_id(k: Kind) -> &'static str {
    match k {
        Kind::Tree => "tree",
        Kind::Mandala => "mandala",
        Kind::Stars => "stars",
        Kind::Cells => "cells",
        Kind::Leaves => "leaves",
        Kind::Skyline => "skyline",
        Kind::Forest => "forest",
        Kind::Mountains => "mountains",
    }
}

pub(crate) fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Tree => tr("Baum", "Tree"),
        Kind::Mandala => "Mandala",
        Kind::Stars => tr("Sterne", "Stars"),
        Kind::Cells => tr("Zellen", "Cells"),
        Kind::Leaves => tr("Blätter", "Leaves"),
        Kind::Skyline => "Skyline",
        Kind::Forest => tr("Wald", "Forest"),
        Kind::Mountains => tr("Berge", "Mountains"),
    }
}

/// What each kind of lamp starts with, as in the standalone app.
pub(crate) fn start(s: &mut Spec, mode: Mode) {
    s.mode = mode;
    let (led, width, ring) = match mode {
        Mode::Wall => (100.0, 640.0, 230.0),
        Mode::Corner => (180.0, 390.0, 85.0),
        Mode::Ceiling => (50.0, 2300.0, 900.0),
    };
    s.led_height = led;
    let p = &mut s.placement;
    (p.x, p.y, p.width, p.ring_height) = (0.0, 0.0, width, ring);
}

/// The layout a new picture gets.
pub(crate) fn lay(s: &mut Spec, source: &Source) {
    s.placement.layout = if source.ring() { Layout::Ring } else { Layout::Flat };
}

/// A name as a file or folder may have it.
pub(crate) fn file_name(name: &str) -> String {
    let clean: String =
        name.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c }).take(80).collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() { "Lamp".into() } else { clean.into() }
}
