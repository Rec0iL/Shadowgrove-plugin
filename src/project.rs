//! What the user made: the lamp, the picture and the name. Its file is the standalone app's
//! (`*.shadowgrove.json`), so either opens what the other saved.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shadowgrove_core::Spec;
use shadowgrove_core::patterns::{self, Kind, Pattern};
use shadowgrove_core::spec::{Layout, Mode, Placement};

use crate::host::Ctx;
use crate::lang::tr;
use crate::layers::{self, Ground, Joins, Layer, Pile};
use crate::picture;

/// Raster the printed shade is worked out on.
const FINE: f64 = 0.15;

/// Letters in a text, counted as the app does.
pub(crate) const MOST_LETTERS: usize = 200;

/// The app's own fonts, each with the name it has in a project file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Font {
    #[default]
    Plain,
    Round,
    Script,
    Serif,
    Stencil,
}

impl Font {
    pub(crate) const ALL: [(Font, &str); 5] = [
        (Font::Plain, "plain"),
        (Font::Round, "round"),
        (Font::Script, "script"),
        (Font::Serif, "serif"),
        (Font::Stencil, "stencil"),
    ];

    pub(crate) fn id(self) -> &'static str {
        Font::ALL.iter().find(|f| f.0 == self).map_or("plain", |f| f.1)
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Font::Plain => include_bytes!("../assets/fonts/plain.ttf"),
            Font::Round => include_bytes!("../assets/fonts/round.ttf"),
            Font::Script => include_bytes!("../assets/fonts/script.ttf"),
            Font::Serif => include_bytes!("../assets/fonts/serif.ttf"),
            Font::Stencil => include_bytes!("../assets/fonts/stencil.ttf"),
        }
    }
}

/// A font file of the user's. It goes along in the project, so the text can still be changed elsewhere.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct OwnFont {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
}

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
        /// Small flaws of a picture that repeats round its middle are left in.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        as_drawn: bool,
    },
    Text {
        text: String,
        font: Font,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        own: Option<OwnFont>,
    },
}

impl Default for Source {
    fn default() -> Self {
        Source::Pattern(Pattern { kind: Kind::Tree, seed: 1, detail: 0.4 })
    }
}

/// What a data URL of the `kind` ("image", "font") holds.
fn from_url(url: &str, kind: &str) -> Option<Vec<u8>> {
    let (_, body) = url.strip_prefix("data:")?.strip_prefix(kind)?.strip_prefix('/')?.split_once(";base64,")?;
    STANDARD.decode(body.trim()).ok()
}

/// A file that came inside a project, as one of the plugin's own: the panel's state stays small and
/// jobs read it. Its path.
fn put(bytes: &[u8], ctx: &Ctx) -> Result<String, String> {
    let dir = ctx.data.join("pictures");
    // shortcut: kept for good, clean up once people collect many large ones
    let path = dir.join(format!("{:016x}", hash(&bytes)));
    std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, bytes)).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

thread_local! {
    /// The pictures read last: a drag asks for all of them again at every step.
    static READ: RefCell<Vec<(Source, Rc<picture::Read>)>> = const { RefCell::new(Vec::new()) };
}

impl Source {
    pub(crate) fn data_url(name: &str, bytes: &[u8], as_drawn: bool) -> Source {
        let url = format!("data:{};base64,{}", picture::mime(bytes), STANDARD.encode(bytes));
        Source::Image { name: name.into(), url, path: String::new(), as_drawn }
    }

    pub(crate) fn text(text: &str, font: Font) -> Source {
        Source::Text { text: text.into(), font, own: None }
    }

    /// The file that belongs to it: a picture, or the font of a text; none for a pattern.
    pub(crate) fn bytes(&self) -> Result<Option<Vec<u8>>, String> {
        let (url, path, kind, lost) = match self {
            Source::Pattern(_) | Source::Text { own: None, .. } => return Ok(None),
            Source::Image { url, path, .. } => (
                url,
                path,
                "image",
                tr("Die Bilddatei fehlt. Wähle sie neu.", "The picture file is gone. Choose it again."),
            ),
            Source::Text { own: Some(OwnFont { url, path, .. }), .. } => (
                url,
                path,
                "font",
                tr("Die Schriftdatei fehlt. Wähle sie neu.", "The font file is gone. Choose it again."),
            ),
        };
        let found = if url.is_empty() { std::fs::read(path).ok() } else { from_url(url, kind) };
        found.map(Some).ok_or_else(|| lost.to_owned())
    }

    pub(crate) fn load(&self) -> Result<Rc<picture::Read>, String> {
        if let Some(r) = self.quick() {
            return Ok(r);
        }
        let r = match self {
            Source::Text { .. } => self.written()?,
            _ => {
                let as_drawn = matches!(self, Source::Image { as_drawn: true, .. });
                let r = picture::read(&self.bytes()?.unwrap_or_default(), as_drawn)?;
                if let Source::Image { path, .. } = self
                    && !path.is_empty()
                {
                    picture::keep(Path::new(path), as_drawn, &r);
                }
                r
            }
        };
        Ok(self.noted(r))
    }

    fn written(&self) -> Result<picture::Read, String> {
        let Source::Text { text, font, .. } = self else { return Err(String::new()) };
        let file = self.bytes()?.unwrap_or_else(|| font.bytes().to_vec());
        picture::write(text, file, Font::Plain.bytes())
    }

    fn noted(&self, r: picture::Read) -> Rc<picture::Read> {
        let r = Rc::new(r);
        READ.with_borrow_mut(|all| {
            all.truncate(layers::MOST - 1);
            all.insert(0, (self.clone(), r.clone()));
        });
        r
    }

    /// The picture if it takes no time: a pattern, a text, or a file read before.
    pub(crate) fn quick(&self) -> Option<Rc<picture::Read>> {
        let noted = READ.with_borrow(|all| all.iter().find(|(s, _)| s == self).map(|(_, r)| r.clone()));
        noted.or_else(|| match self {
            Source::Pattern(p) => {
                let picture = patterns::make(&Pattern { detail: p.detail.clamp(0.0, 1.0), ..*p });
                Some(self.noted(picture::Read { picture, uneven: false, em: 0.0, lacks: false }))
            }
            Source::Image { path, as_drawn, .. } if !path.is_empty() => {
                picture::read_kept(Path::new(path), *as_drawn).map(|r| self.noted(r))
            }
            Source::Text { .. } => self.written().ok().map(|r| self.noted(r)),
            Source::Image { .. } => None,
        })
    }

    /// For the panel: until the picture is read as it is now set, the way it was before.
    pub(crate) fn shown(&self) -> Option<Rc<picture::Read>> {
        self.quick().or_else(|| match self {
            Source::Image { path, as_drawn, .. } => picture::read_kept(Path::new(path), !as_drawn).map(Rc::new),
            _ => None,
        })
    }

    /// With its file as one of the plugin's own.
    pub(crate) fn settled(mut self, ctx: &Ctx) -> Result<Source, String> {
        let bytes = self.bytes()?;
        if let Source::Image { url, path, .. } | Source::Text { own: Some(OwnFont { url, path, .. }), .. } = &mut self
            && !url.is_empty()
        {
            *path = put(&bytes.unwrap_or_default(), ctx)?;
            url.clear();
        }
        Ok(self)
    }

    /// With its file inside, for a project file.
    fn packed(&self) -> Result<Source, String> {
        Ok(match (self, self.bytes()?) {
            (Source::Image { name, as_drawn, .. }, Some(bytes)) => Source::data_url(name, &bytes, *as_drawn),
            (Source::Text { text, font, own: Some(own) }, Some(bytes)) => {
                let url = format!("data:font/ttf;base64,{}", STANDARD.encode(bytes));
                let own = Some(OwnFont { name: own.name.clone(), url, path: String::new() });
                Source::Text { text: text.clone(), font: *font, own }
            }
            _ => self.clone(),
        })
    }

    /// Whether it may come from outside. Only this session's own state may name a file; one from
    /// outside brings its picture along.
    pub(crate) fn sound(&self) -> bool {
        match self {
            Source::Pattern(_) => true,
            Source::Image { url, path, .. } => path.is_empty() && url.starts_with("data:image/"),
            Source::Text { text, own, .. } => {
                !text.trim().is_empty()
                    && text.encode_utf16().count() <= MOST_LETTERS
                    && own.as_ref().is_none_or(|o| o.path.is_empty() && o.url.starts_with("data:font/"))
            }
        }
    }

    pub(crate) fn ring(&self) -> bool {
        matches!(self, Source::Pattern(p) if p.kind.ring())
    }

    /// What to call it.
    pub(crate) fn label(&self) -> String {
        match self {
            Source::Pattern(p) => kind_name(p.kind).into(),
            Source::Image { name, .. } => name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem).into(),
            Source::Text { text, .. } => text.split_whitespace().collect::<Vec<_>>().join(" "),
        }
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
    /// In a project file `joins` stands in the spec's placement, where the app has it.
    #[serde(flatten)]
    pub pile: Pile,
}

/// Before there were other shapes, every corner lamp was a diamond, whatever its settings say.
pub(crate) fn from_before(spec: &mut Value) {
    if spec["mode"] == "corner" && spec.get("pointed").is_none() {
        (spec["sides"], spec["pointed"]) = (json!(4), json!(true));
    }
}

/// A placement in the range the engine can deal with.
fn tamed(p: &Placement) -> Placement {
    Spec { placement: p.clone(), ..Spec::default() }.sanitized().0.placement
}

impl Project {
    pub(crate) fn new(name: &str, spec: &Spec, source: &Source) -> Project {
        let spec = Spec { cell: FINE, ..spec.clone() }.sanitized().0;
        Project {
            app: app(),
            version: version(),
            name: name.trim().into(),
            spec,
            source: source.clone(),
            pile: Pile::default(),
        }
    }

    /// With more pictures.
    pub(crate) fn with(self, pile: &Pile) -> Project {
        let mut pile = pile.clone();
        pile.others.truncate(layers::MOST - 1);
        pile.below = pile.below.min(pile.others.len());
        for l in &mut pile.others {
            l.placement.on = tamed(&l.placement.on);
        }
        Project { pile, ..self }
    }

    /// Every picture, the lowest first.
    pub(crate) fn all(&self) -> Vec<Layer> {
        self.pile.all(&self.spec.placement, &self.source)
    }

    /// What the engine builds from: several pictures become one, no longer than `most` pixels.
    pub(crate) fn whole(&self, most: f64) -> Result<(Spec, Rc<picture::Read>), String> {
        if self.pile.others.is_empty() {
            return Ok((self.spec.clone(), self.source.load()?));
        }
        let all = self.all();
        let read = all.iter().map(|l| l.source.load()).collect::<Result<Vec<_>, _>>()?;
        let pairs: Vec<_> = read.iter().zip(&all).map(|(r, l)| (&r.picture, &l.placement)).collect();
        let (picture, placement) = layers::compose(&pairs, Ground::of(&self.spec), most);
        let lacks = read.iter().any(|r| r.lacks);
        Ok((Spec { placement, ..self.spec.clone() }, Rc::new(picture::Read { picture, uneven: false, em: 0.0, lacks })))
    }

    pub(crate) fn parse(text: &str) -> Result<Project, String> {
        let damaged = || {
            tr("Diese Projektdatei ist beschädigt oder zu neu.", "This project file is damaged or too new.").to_owned()
        };
        let mut v: Value = serde_json::from_str(text).map_err(|_| damaged())?;
        if v["app"] != app() {
            return Err(tr("Das ist kein Shadowgrove-Projekt.", "This is not a Shadowgrove project.").into());
        }
        if v["spec"].is_object() {
            from_before(&mut v["spec"]);
            if let Some(joins) = v["spec"]["placement"].as_object_mut().and_then(|p| p.remove("joins")) {
                v["joins"] = joins;
            }
        }
        let p: Project = serde_json::from_value(v).map_err(|_| damaged())?;
        if !p.all().iter().all(|l| l.source.sound()) {
            return Err(damaged());
        }
        Ok(Project::new(&p.name, &p.spec, &p.source).with(&p.pile))
    }

    /// The project file's text, with every picture in it.
    pub(crate) fn file(&self) -> Result<String, String> {
        let mut p = Project { source: self.source.packed()?, ..self.clone() };
        for l in &mut p.pile.others {
            l.source = l.source.packed()?;
        }
        let mut v = serde_json::to_value(&p).map_err(|e| e.to_string())?;
        v.as_object_mut().map(|o| o.remove("joins"));
        v["spec"]["placement"]["joins"] = json!(Joins::id(self.pile.joins));
        Ok(v.to_string())
    }

    /// The name, or one from the picture.
    pub(crate) fn title(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        // The lowest one: it stays when another one is worked on.
        let all = self.all();
        crate::lang::tf!("Lampe {}", "Lamp {}", all[0].source.label())
    }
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

/// What each kind of lamp starts with, as in the standalone app. A lamp with four sides stands on a
/// corner in a corner, and flat elsewhere.
pub(crate) fn start(s: &mut Spec, mode: Mode) {
    s.mode = mode;
    s.pointed = mode == Mode::Corner && s.sides == 4;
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
