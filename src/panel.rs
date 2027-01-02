//! The panel: the lamp on its wall at the left, four steps at the right (picture, lamp, where the
//! picture lies, printing), as `docs/plugin-design.md` of Meshgrove asks for.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use meshgrove_plugin_api::MeshData;
use meshgrove_plugin_api::ui::{
    Axis, BundleOutcome, Canvas, CanvasChange, Choice, Effect, Event, FormRow, JobSpec, Level, MeshDimension,
    MeshOverlay, Node, PickInto, Shape, Stroke, Tab, TextStyle, Unit, View,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shadowgrove_core::patterns::Pattern;
use shadowgrove_core::shade::RIM;
use shadowgrove_core::spec::{
    COVER, Cells, CoverPicture, Layout, LedKind, Mode, Placement, Power, SwitchKind, UsbMount,
};
use shadowgrove_core::{Picture, Spec, base};

use crate::host::Ctx;
use crate::jobs::{Make, Test, grams, part_name};
use crate::lang::{self, num, size3, tf, tr};
use crate::layers::{self, Ground, Joins, Layer, Pile, Spot};
use crate::picture;
use crate::preview::{self, Facts};
use crate::project::{
    Font, KINDS, MOST_LETTERS, OwnFont, Project, Source, file_name, from_before, kind_id, kind_name, lay, start,
};
use crate::wall;

const STEP_PRINT: usize = 3;
/// Width of the picture tiles and of the parts under the 3D view, in points.
const TILE: f32 = 108.0;
const PART: f32 = 80.0;
const WALL: &str = "#e9cf9f";
const SHADOW: &str = "#2b2634";
/// The frame of the picture being worked on.
const CHOSEN: &str = "#2f7fd0";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Show {
    /// The lamp on its wall, with the shadow.
    #[default]
    Room,
    Lamp,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Place {
    Inbox,
    #[default]
    Folder,
    Chosen,
}

/// What survives a restart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    pub name: String,
    pub spec: Spec,
    pub source: Source,
    pub pile: Pile,
    /// Width and height are set one by one.
    pub free: bool,
    pub printer: Option<String>,
    pub step: usize,
    /// The furthest step the user has been to.
    pub reached: usize,
    pub show: Show,
    pub more: bool,
    pub place: Place,
    pub target: Option<String>,
    pub target_label: Option<String>,
    pub no_list: bool,
    pub only_shade: bool,
}

impl State {
    pub(crate) fn of(p: &Project) -> State {
        let p = p.clone();
        State { name: p.name, spec: p.spec, source: p.source, pile: p.pile, ..State::default() }
    }

    /// Every picture, the lowest first.
    pub(crate) fn all(&self) -> Vec<Layer> {
        self.pile.all(&self.spec.placement, &self.source)
    }

    /// Lays the pictures out anew; `at` is the one to work on.
    fn lay(&mut self, all: Vec<Layer>, at: usize) {
        let (here, pile) = Pile::split(all, at);
        (self.source, self.spec.placement, self.pile) = (here.source, here.placement.on, pile);
    }

    /// The lowest picture says what happens around all of them.
    fn surround(&self) -> bool {
        self.all()[0].placement.on.surround
    }

    /// One more picture on top of the others, to work on; `tall`: its height for its width.
    fn add(&mut self, source: Source, tall: f64) {
        let mut all = self.all();
        if all.len() < layers::MOST {
            let on = layers::free_spot(&self.spec, &all, tall);
            all.push(Layer { source, placement: Spot { on, joins: Joins::Adds } });
            self.lay(all, self.pile.others.len() + 1);
        }
    }

    /// Takes one out, or puts it elsewhere in the pile. Whatever lies lowest then takes over what
    /// happens around the pictures.
    fn reorder(&mut self, change: impl FnOnce(&mut Vec<Layer>) -> usize) {
        let mut all = self.all();
        let around = std::mem::take(&mut all[0].placement.on.surround);
        let at = change(&mut all);
        all[0].placement.on.surround = around;
        self.lay(all, at);
    }

    /// Another picture in place of the one being worked on.
    fn replace(&mut self, source: Source) {
        let p = &mut self.spec.placement;
        (p.invert, p.threshold, p.smooth) = (false, 0.5, 0.0);
        self.source = source;
    }

    /// The text as `change` leaves it. Its letters keep their size.
    fn rewrite(&mut self, change: impl FnOnce(&mut String, &mut Font, &mut Option<OwnFont>)) -> Result<(), String> {
        let mut next = self.source.clone();
        let Source::Text { text, font, own } = &mut next else { return Ok(()) };
        change(text, font, own);
        let size = |r: &picture::Read| r.picture.w as f64 / r.em;
        let now = size(&*next.load()?);
        if let Ok(was) = self.source.load() {
            self.spec.placement.width *= now / size(&was);
        }
        self.source = next;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Busy {
    Lamp,
    Test,
}

/// A new picture and what it replaced, to go back to when it cannot be used.
type Before = (Source, Layer);

pub(crate) struct Panel {
    pub ctx: Ctx,
    pub state: State,
    /// The preview shown, and the one being worked out.
    pub preview: Option<String>,
    pub job: Option<String>,
    /// A preview that could not be made, and why: not tried again.
    failed: Option<(String, String)>,
    progress: Option<(f32, String)>,
    pub busy: Option<Busy>,
    /// The part shown alone.
    pub selected: Option<usize>,
    revision: u64,
    /// Where the drag going on began, and the placement then.
    drag: Option<([f32; 2], [f64; 3])>,
    before: Option<Before>,
    /// The picture worked on before more were added, until those are read.
    added: Option<Layer>,
    make_after_pick: bool,
    /// The picture as the canvas needs it and where it lies, with what it was made from.
    drawn: RefCell<Option<(String, Picture, Placement)>>,
    /// Small pictures of the pictures.
    tiles: RefCell<HashMap<String, String>>,
}

impl Panel {
    pub(crate) fn new(state: Option<&str>, ctx: Ctx) -> Panel {
        lang::set(&ctx.info);
        let read = |s: &str| {
            let mut v: Value = serde_json::from_str(s).ok()?;
            if v["spec"].is_object() {
                from_before(&mut v["spec"]);
            }
            serde_json::from_value::<State>(v).ok()
        };
        let mut state = state.and_then(read).unwrap_or_default();
        state.pile = Project::new("", &state.spec, &state.source).with(&state.pile).pile;
        let mut failed = None;
        for source in std::iter::once(&mut state.source).chain(state.pile.others.iter_mut().map(|l| &mut l.source)) {
            match source.clone().settled(&ctx) {
                Ok(s) => *source = s,
                Err(e) => {
                    *source = Source::default();
                    failed = Some((String::new(), e));
                }
            }
        }
        (state.step, state.reached) = (state.step.min(STEP_PRINT), state.reached.min(STEP_PRINT));
        state.spec = state.spec.sanitized().0;
        let mut panel = Panel {
            ctx,
            state,
            preview: None,
            job: None,
            failed,
            progress: None,
            busy: None,
            selected: None,
            revision: 1,
            drag: None,
            before: None,
            added: None,
            make_after_pick: false,
            drawn: RefCell::new(None),
            tiles: RefCell::default(),
        };
        let key = preview::key(&panel.project());
        panel.preview = preview::ready(&panel.ctx.preview_dir(), &key).then_some(key);
        panel
    }

    pub(crate) fn snapshot(&self) -> String {
        serde_json::to_string(&self.state).unwrap_or_default()
    }

    pub(crate) fn project(&self) -> Project {
        let s = &self.state;
        let bed = self.ctx.printer(s.printer.as_deref()).1;
        Project::new(&s.name, &Spec { bed, ..s.spec.clone() }, &s.source).with(&s.pile)
    }

    fn facts(&self) -> Option<Facts> {
        preview::facts(&self.ctx.preview_dir(), self.preview.as_deref()?)
    }

    // ---- events

    /// Works out what is shown, one job at a time: what changed meanwhile is looked at when it ends.
    fn refresh(&mut self) -> Vec<Effect> {
        if self.job.is_some() {
            return Vec::new();
        }
        let project = self.project();
        let key = preview::key(&project);
        if self.preview.as_ref() == Some(&key) || self.failed.as_ref().is_some_and(|f| f.0 == key) {
            return Vec::new();
        }
        if preview::ready(&self.ctx.preview_dir(), &key) {
            self.shown(key);
            return Vec::new();
        }
        self.job = Some(key.clone());
        self.progress = None;
        vec![Effect::StartJobs {
            jobs: vec![JobSpec {
                id: format!("preview:{key}"),
                kind: "preview".into(),
                params: json!(crate::jobs::Preview { project, key }),
                label: Some(tr("Vorschau der Lampe", "Preview of the lamp").into()),
            }],
        }]
    }

    fn shown(&mut self, key: String) {
        self.preview = Some(key);
        self.failed = None;
        self.revision += 1;
        let parts = self.facts().map_or(0, |f| f.parts.len());
        self.selected = self.selected.filter(|&i| i < parts);
    }

    pub(crate) fn event(&mut self, event: Event) -> Vec<Effect> {
        lang::set(&self.ctx.info);
        match event {
            Event::Click { id } => self.click(&id),
            Event::Changed { id, value } => {
                self.change(&id, &value);
                self.state.spec = self.state.spec.clone().sanitized().0;
                self.refresh()
            }
            Event::Canvas { change: CanvasChange::Drag { from, to }, .. } => {
                self.dragged(from, to);
                self.refresh()
            }
            Event::FilePicked { id, name, path } => self.picked(&id, name, path),
            Event::Canvas { change: CanvasChange::Click { x, y, .. }, .. } => {
                let (rx, ry) = self.extent();
                let at = [f64::from(x) - rx, ry - f64::from(y)];
                let inner = Ground::of(&self.project().spec).inner;
                let all = self.state.all();
                let under =
                    |l: &Layer| layers::holds(&l.placement.on, l.source.shown().map_or(1.0, |r| r.tall()), inner, at);
                self.drag = None;
                if let Some(i) = all.iter().rposition(under) {
                    self.state.lay(all, i);
                }
                self.refresh()
            }
            Event::FolderPicked { target, label, .. } => {
                let s = &mut self.state;
                (s.target, s.target_label, s.place) = (Some(target), Some(label), Place::Chosen);
                if std::mem::take(&mut self.make_after_pick) { self.make() } else { Vec::new() }
            }
            Event::JobProgress { fraction, message, .. } => {
                self.progress = Some((fraction, message));
                Vec::new()
            }
            Event::JobFinished { job, result, error } => self.finished(&job, result, error),
            Event::HostChanged { info } => {
                self.ctx.info = info;
                lang::set(&self.ctx.info);
                self.refresh()
            }
            Event::BundleFinished { title, outcome } => {
                let (text, level) = match outcome {
                    BundleOutcome::Applied { .. } => {
                        (tf!("{}: in der Bibliothek", "{}: in the library", title), Level::Success)
                    }
                    BundleOutcome::Queued => {
                        (tf!("{}: wartet in der Prüfung", "{}: waits in the review", title), Level::Info)
                    }
                    BundleOutcome::Refused => (
                        tr(
                            "Shadowgrove darf keine Dateien in die Bibliothek legen (Einstellungen → Plugins).",
                            "Shadowgrove may not put files into the library (Settings → Plugins).",
                        )
                        .into(),
                        Level::Error,
                    ),
                    BundleOutcome::Failed { error } => (format!("{title}: {error}"), Level::Error),
                };
                vec![Effect::Toast { text, level }]
            }
            _ => Vec::new(),
        }
    }

    fn picked(&mut self, id: &str, name: String, path: String) -> Vec<Effect> {
        let say = |text: String| vec![Effect::Toast { text, level: Level::Error }];
        let s = &mut self.state;
        if id == "font" {
            let name = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem).to_owned();
            let own = Some(OwnFont { name, url: String::new(), path });
            return s.rewrite(|_, _, o| *o = own).map_or_else(say, |()| self.refresh());
        }
        let bytes = std::fs::read(&path).unwrap_or_default();
        let source = Source::Image { name, url: String::new(), path, as_drawn: false };
        if id == "add" {
            if s.pile.others.len() + 1 >= layers::MOST {
                return say(full().into());
            }
            let was = s.all().swap_remove(s.pile.below);
            s.add(source, picture::tallness(&bytes).unwrap_or(1.0));
            self.added.get_or_insert(was);
            return self.refresh();
        }
        // Two picked in a row: what was there before the first one counts.
        let was = s.all().swap_remove(s.pile.below);
        let old = self.before.take().filter(|b| b.0 == was.source).map_or(was, |b| b.1);
        self.before = Some((source.clone(), old));
        s.replace(source);
        lay(&mut s.spec, &s.source);
        self.refresh()
    }

    /// A new picture could not be used: the one it replaced comes back, an added one goes.
    fn undo_picture(&mut self) {
        let unread = |s: &Source| matches!(s, Source::Image { .. }) && s.quick().is_none();
        let s = &mut self.state;
        let mut all = s.all();
        let Some(bad) = all.iter().position(|l| unread(&l.source)) else { return };
        match self.before.take_if(|b| b.0 == all[bad].source) {
            Some((_, old)) => {
                all[bad] = old;
                s.lay(all, s.pile.below);
            }
            None if all.len() > 1 => {
                let below = s.pile.below;
                let was = self.added.clone();
                s.reorder(|all| {
                    all.remove(bad);
                    let chosen = was.and_then(|w| all.iter().position(|l| *l == w));
                    chosen.unwrap_or(below - usize::from(bad < below)).min(all.len() - 1)
                });
            }
            None => {}
        }
    }

    fn click(&mut self, id: &str) -> Vec<Effect> {
        let ready = self.ready();
        let s = &mut self.state;
        match id {
            "step_back" => s.step = s.step.saturating_sub(1),
            "step_next" => s.step = (s.step + 1).min(STEP_PRINT),
            "more" => s.more = !s.more,
            "own" | "add" => {
                return vec![Effect::OpenFileDialog {
                    id: if id == "own" { "picture" } else { "add" }.into(),
                    title: Some(tr("Bild für den Schatten", "Picture for the shadow").into()),
                    extensions: picture::EXTENSIONS.map(String::from).to_vec(),
                    multiple: id == "add",
                    into: PickInto::Data,
                }];
            }
            "font_file" => {
                return vec![Effect::OpenFileDialog {
                    id: "font".into(),
                    title: Some(tr("Schrift für den Text", "Font for the text").into()),
                    extensions: ["ttf", "otf"].map(String::from).to_vec(),
                    multiple: false,
                    into: PickInto::Data,
                }];
            }
            "write" | "add_text" => {
                let source = Source::text(tr("Hallo", "Hello"), Font::Plain);
                if id == "add_text" {
                    s.add(source.clone(), source.quick().map_or(1.0, |r| r.tall()));
                } else {
                    s.replace(source);
                    lay(&mut s.spec, &s.source);
                }
            }
            "up" | "down" => {
                let (at, last) = (s.pile.below, s.pile.others.len());
                let to = if id == "up" { (at + 1).min(last) } else { at.saturating_sub(1) };
                s.reorder(|all| {
                    all.swap(at, to);
                    to
                });
            }
            "remove" if !s.pile.others.is_empty() => {
                let at = s.pile.below;
                s.reorder(|all| {
                    all.remove(at);
                    at.min(all.len() - 1)
                });
            }
            "reset" => {
                let (mode, placement, bed) = (s.spec.mode, s.spec.placement.clone(), s.spec.bed);
                let mut spec = Spec::default();
                start(&mut spec, mode);
                (s.spec, s.free) = (Spec { placement, bed, ..spec }, false);
                s.only_shade = false;
            }
            "another" => {
                if let Source::Pattern(p) = &mut s.source {
                    p.seed = p.seed.wrapping_add(1);
                }
            }
            "centre" => {
                let p = &mut s.spec.placement;
                (p.x, p.y, p.rotation) = (0.0, 0.0, 0.0);
            }
            "folder" => return vec![pick_folder()],
            "test" if self.busy.is_none() => return self.make_test(),
            "make" if ready => {
                if s.place == Place::Chosen && s.target.is_none() {
                    self.make_after_pick = true;
                    return vec![pick_folder()];
                }
                return self.make();
            }
            _ => {
                if let Some(kind) = id.strip_prefix("kind:").and_then(|k| KINDS.into_iter().find(|&x| kind_id(x) == k))
                {
                    let was = s.source.ring();
                    let detail = if let Source::Pattern(p) = &s.source { p.detail } else { 0.4 };
                    let own = !matches!(s.source, Source::Pattern(_));
                    s.replace(Source::Pattern(Pattern { kind, seed: 1, detail }));
                    if own || was != s.source.ring() {
                        lay(&mut s.spec, &s.source);
                    }
                } else if let Some(at) = id.strip_prefix("layer:").and_then(|i| i.parse().ok()) {
                    let all = s.all();
                    if at < all.len() {
                        s.lay(all, at);
                    }
                } else if let Some(part) = id.strip_prefix("part:") {
                    let pick = part.parse().ok();
                    self.selected = if pick == self.selected { None } else { pick };
                    self.revision += 1;
                }
            }
        }
        let s = &mut self.state;
        s.reached = s.reached.max(s.step);
        self.refresh()
    }

    fn change(&mut self, id: &str, value: &Value) {
        let s = &mut self.state;
        let text = value.as_str().unwrap_or_default();
        let on = value.as_bool().unwrap_or_default();
        if let Some(v) = value.as_f64().filter(|v| v.is_finite())
            && let Some(n) = number(id)
        {
            let (lo, hi) = (n.range)(&s.spec);
            (n.set)(&mut s.spec, v.clamp(lo, hi));
            return;
        }
        match id {
            "step" => {
                s.step = value.as_u64().map_or(s.step, |v| (v as usize).min(STEP_PRINT));
                s.reached = s.reached.max(s.step);
            }
            "show" => {
                s.show = if text == "lamp" { Show::Lamp } else { Show::Room };
                self.selected = None;
                self.revision += 1;
            }
            "name" => s.name = text.trim().chars().take(80).collect(),
            "detail" => {
                if let (Source::Pattern(p), Some(v)) = (&mut s.source, value.as_f64()) {
                    p.detail = (v / 100.0).clamp(0.0, 1.0);
                }
            }
            "mode" => {
                let mode = match text {
                    "corner" => Mode::Corner,
                    "ceiling" => Mode::Ceiling,
                    _ => Mode::Wall,
                };
                if mode != s.spec.mode {
                    let inner = |s: &Spec| Ground::of(&s.clone().sanitized().0).inner;
                    let (was, before) = (s.spec.placement.clone(), inner(&s.spec));
                    start(&mut s.spec, mode);
                    if !s.pile.others.is_empty() {
                        // Several pictures grow or shrink together, so that they stay as they are to each other.
                        let k = inner(&s.spec) / before;
                        s.spec.placement = was;
                        for p in std::iter::once(&mut s.spec.placement)
                            .chain(s.pile.others.iter_mut().map(|l| &mut l.placement.on))
                        {
                            for v in [&mut p.x, &mut p.y, &mut p.width, &mut p.ring_height] {
                                *v = (*v * k).round();
                            }
                        }
                    }
                }
            }
            "sides" => {
                s.spec.pointed = text == "diamond";
                s.spec.sides = text.parse().unwrap_or(4);
            }
            "regular" => {
                s.free = !on;
                if on {
                    s.spec.tall = 1.0;
                }
            }
            "side_numbers" => s.spec.side_numbers = on,
            "cap_picture" => s.spec.cap_picture = on,
            "words" => {
                let text: String = text
                    .chars()
                    .scan(0, |n, c| {
                        *n += c.len_utf16();
                        (*n <= MOST_LETTERS).then_some(c)
                    })
                    .collect();
                // An empty field is no picture: the last text stays.
                if !text.trim().is_empty()
                    && let Err(e) = s.rewrite(|t, _, _| *t = text)
                {
                    self.failed = Some((String::new(), e));
                }
            }
            "font" => {
                if let Some(&(font, _)) = Font::ALL.iter().find(|f| f.1 == text) {
                    let _ = s.rewrite(|_, f, own| (*f, *own) = (font, None));
                }
            }
            "joins" => s.pile.joins = Joins::ALL.iter().find(|j| j.1 == text).map_or(Joins::Adds, |j| j.0),
            "one_piece" => s.spec.one_piece = on,
            "blackout" => s.spec.blackout = on,
            "frame_tabs" => s.spec.frame_tabs = on,
            "clear_tube" => s.spec.clear_tube = on,
            "cover_picture" => {
                s.spec.cover_picture = match text {
                    "inlay" => CoverPicture::Inlay,
                    "glued" => CoverPicture::Glued,
                    _ => CoverPicture::None,
                }
            }
            "power" => {
                s.spec.power = if text == "usb_c" { Power::UsbC } else { Power::Battery };
                match text {
                    "aaa" => s.spec.cells = Cells::Aaa,
                    "aa" => s.spec.cells = Cells::Aa,
                    _ => {}
                }
            }
            "led_kind" => {
                let star = text == "star";
                (s.spec.led_kind, s.spec.led_spot) = if star { (LedKind::Star, 1.0) } else { (LedKind::Hat, 1.6) };
                if star && s.spec.tube_inner < s.spec.bore() {
                    (s.spec.tube_outer, s.spec.tube_inner) = (30.0, 26.0);
                }
            }
            "usb" => {
                let Some(&(.., mount, [w, l, t])) = SOCKETS.iter().find(|p| p.0 == text) else { return };
                (s.spec.usb_mount, s.spec.usb_width) = (mount, w);
                match mount {
                    UsbMount::Board => s.spec.usb_length = l,
                    UsbMount::Plate => (s.spec.usb_height, s.spec.usb_thickness) = (l, t),
                }
            }
            "switch_kind" => s.spec.switch_kind = if text == "slot" { SwitchKind::Slot } else { SwitchKind::Button },
            "switch" => {
                // Heads usual for each hole.
                let (hole, head) = match text {
                    "6" => (6.0, 10.0),
                    "16" => (16.0, 18.0),
                    "19" => (19.0, 22.0),
                    "22" => (22.0, 25.0),
                    _ => (12.0, 14.0),
                };
                (s.spec.switch_hole, s.spec.switch_head) = (hole, head);
            }
            "magnets" => {
                s.spec.magnets = on;
                s.only_shade &= on;
            }
            "layout" => s.spec.placement.layout = if text == "ring" { Layout::Ring } else { Layout::Flat },
            "even" => {
                if let Source::Image { as_drawn, .. } = &mut s.source {
                    *as_drawn = !on;
                }
            }
            "invert" => s.spec.placement.invert = on,
            "surround" => {
                let mut all = s.all();
                all[0].placement.on.surround = on;
                s.lay(all, s.pile.below);
            }
            "bridges" => s.spec.bridges = on,
            "braces" => s.spec.braces = on,
            "printer" => s.printer = Some(text.into()),
            "only_shade" => s.only_shade = on,
            "print_list" => s.no_list = !on,
            "place" => {
                s.place = match text {
                    "inbox" => Place::Inbox,
                    "chosen" => Place::Chosen,
                    _ => Place::Folder,
                }
            }
            _ => {}
        }
    }

    /// The picture follows the pointer: moved when it lies on the wall, turned when it runs round.
    fn dragged(&mut self, from: [f32; 2], to: [f32; 2]) {
        let (rx, ry) = self.extent();
        let p = &mut self.state.spec.placement;
        let was = match self.drag {
            Some((start, was)) if start == from => was,
            _ => [p.x, p.y, p.rotation],
        };
        self.drag = Some((from, was));
        let wall = |c: [f32; 2]| [f64::from(c[0]) - rx, ry - f64::from(c[1])];
        let (a, b) = (wall(from), wall(to));
        if p.layout == Layout::Ring {
            let turned = (b[0].atan2(b[1]) - a[0].atan2(a[1])).to_degrees();
            p.rotation = (was[2] - turned + 180.0).rem_euclid(360.0) - 180.0;
        } else {
            (p.x, p.y) = ((was[0] + b[0] - a[0]).clamp(-rx, rx), (was[1] + b[1] - a[1]).clamp(-ry, ry));
        }
    }

    fn finished(&mut self, job: &str, result: Option<Value>, error: Option<String>) -> Vec<Effect> {
        self.progress = None;
        if let Some(key) = job.strip_prefix("preview:") {
            if self.job.as_deref() != Some(key) {
                return Vec::new();
            }
            self.job = None;
            let mut out = Vec::new();
            match error {
                None => {
                    // A picture chosen meanwhile has not been read yet.
                    self.before.take_if(|b| b.0.quick().is_some());
                    self.added.take_if(|_| self.state.all().iter().all(|l| l.source.quick().is_some()));
                    self.shown(key.into());
                }
                Some(e) => {
                    out.push(Effect::Toast { text: e.clone(), level: Level::Error });
                    self.failed = Some((key.into(), e));
                    if self.stuck() {
                        self.undo_picture();
                    }
                }
            }
            out.extend(self.refresh());
            return out;
        }
        self.busy = None;
        match (result, error) {
            (Some(r), None) => match serde_json::from_value(r["bundle"].clone()) {
                Ok(bundle) => vec![Effect::ApplyBundle { bundle }],
                Err(e) => vec![Effect::Toast { text: e.to_string(), level: Level::Error }],
            },
            (_, Some(e)) => vec![Effect::Toast { text: e, level: Level::Error }],
            _ => Vec::new(),
        }
    }

    /// Whether the files can be made: not while a new picture is still being read.
    fn ready(&self) -> bool {
        self.busy.is_none() && self.state.all().iter().all(|l| l.source.shown().is_some()) && !self.stuck()
    }

    /// What is set cannot be worked out.
    fn stuck(&self) -> bool {
        self.failed.as_ref().is_some_and(|f| f.0 == preview::key(&self.project()))
    }

    fn target(&self) -> Option<String> {
        self.state.target.clone().filter(|_| self.state.place == Place::Chosen)
    }

    fn make(&mut self) -> Vec<Effect> {
        let s = &self.state;
        let make = Make {
            project: self.project(),
            only_shade: s.only_shade && s.spec.magnets,
            print_list: !s.no_list,
            inbox: s.place == Place::Inbox,
            target: self.target(),
        };
        let label = make.project.title();
        self.busy = Some(Busy::Lamp);
        self.work("generate", json!(make), label)
    }

    fn make_test(&mut self) -> Vec<Effect> {
        let inbox = self.state.place == Place::Inbox;
        let test = Test { spec: self.project().spec, inbox, target: self.target() };
        self.busy = Some(Busy::Test);
        self.work("test", json!(test), tr("Testdruck", "Test print").into())
    }

    fn work(&mut self, kind: &str, params: Value, label: String) -> Vec<Effect> {
        self.progress = None;
        vec![Effect::StartJobs {
            jobs: vec![JobSpec { id: kind.into(), kind: kind.into(), params, label: Some(label) }],
        }]
    }

    // ---- the left side

    pub(crate) fn mesh(&self, key: &str) -> Option<MeshData> {
        let (dir, preview) = (self.ctx.preview_dir(), self.preview.as_deref()?);
        let whole = if self.state.show == Show::Lamp { "lamp" } else { "room" };
        match (key, self.selected) {
            ("view", Some(i)) => preview::read(&dir, preview, &i.to_string()),
            ("view", None) => preview::read(&dir, preview, whole),
            ("colours", None) => preview::read(&dir, preview, &format!("{whole}-colours")),
            ("whole", _) => preview::read(&dir, preview, "lamp"),
            _ => preview::read(&dir, preview, key.strip_prefix("part:")?),
        }
    }

    pub(crate) fn view(&self) -> View {
        lang::set(&self.ctx.info);
        let facts = self.facts();
        View::new(Node::Split {
            vertical: false,
            ratio: 0.5,
            first: Box::new(self.model(facts.as_ref())),
            second: Box::new(self.steps(facts.as_ref())),
        })
    }

    fn model(&self, facts: Option<&Facts>) -> Node {
        let s = &self.state;
        let part = self.selected.and_then(|i| facts?.parts.get(i));
        let mut tools = Vec::new();
        if facts.is_some() {
            let selected = if s.show == Show::Lamp { "lamp" } else { "room" };
            let room = match s.spec.mode {
                Mode::Ceiling => tr("An der Decke", "On the ceiling"),
                Mode::Corner => tr("In der Ecke", "In the corner"),
                Mode::Wall => tr("An der Wand", "On the wall"),
            };
            tools.push(radio("show", &[("room", room), ("lamp", tr("Die Lampe", "The lamp"))], selected));
        }
        if self.job.is_some() || self.busy.is_some() {
            let (fraction, what) = self.progress.clone().map_or((None, String::new()), |(f, w)| (Some(f), w));
            let text = match self.busy {
                Some(Busy::Lamp) => tf!("Dateien werden erzeugt … {}", "Making the files … {}", what),
                Some(Busy::Test) => tr("Testdruck wird erzeugt …", "Making the test print …").into(),
                None => tf!("Vorschau wird berechnet … {}", "Working out the preview … {}", what),
            };
            tools.push(Node::Progress { fraction, text: Some(text) });
        }
        let caption = match (part, facts, s.show) {
            (Some(r), ..) => Some(tf!(
                "{}, {}, wie gedruckt. Rahmen: der Druckraum.",
                "{}, {}, as printed. Frame: the build volume.",
                part_name(&r.name),
                size3(r.size)
            )),
            (_, Some(_), Show::Room) => {
                Some(tr("So sieht es im Dunkeln aus.", "What it looks like in the dark.").into())
            }
            _ => None,
        };
        let frame = part.map(|r| {
            let bed = self.ctx.printer(s.printer.as_deref()).1;
            let mid = [r.size[0] / 2.0, r.size[1] / 2.0];
            [
                [(mid[0] - bed[0] / 2.0) as f32, (mid[1] - bed[1] / 2.0) as f32, 0.0],
                [(mid[0] + bed[0] / 2.0) as f32, (mid[1] + bed[1] / 2.0) as f32, bed[2] as f32],
            ]
        });
        let whole = part.is_none() && facts.is_some();
        let overlay = whole.then(|| MeshOverlay {
            key: "colours".into(),
            revision: self.revision,
            palette: wall::palette(s.show == Show::Lamp),
        });
        let dimensions = facts.filter(|_| whole && s.show == Show::Lamp).map_or(Vec::new(), |f| self.dimensions(f));
        let view = Node::MeshView {
            id: "view".into(),
            key: "view".into(),
            revision: self.revision,
            height: None,
            bed: None,
            frame,
            paint: None,
            overlay,
            tools,
            caption,
            fit_model: true,
            dimensions,
        };
        let Some(f) = facts else { return view };
        // One row of parts in a window of usual height; the rest scrolls, the border can be dragged.
        Node::Split { vertical: true, ratio: 0.77, first: Box::new(view), second: Box::new(self.strip(f)) }
    }

    /// The lamp's width, which can be typed anew, and how far it stands out.
    fn dimensions(&self, f: &Facts) -> Vec<MeshDimension> {
        let s = &self.state.spec;
        let bounds = f.bounds.map(|c| c.map(|v| v as f32));
        let size = |k: usize| f.bounds[1][k] - f.bounds[0][k];
        // Only where the width across is twice the shade's own measure.
        let plain = s.sides.is_multiple_of(4) && s.regular() && !s.pointed && s.hidden == 0.0 && !s.cornered();
        let width = MeshDimension {
            id: "outer".into(),
            bounds,
            axis: Axis::X,
            value: size(0),
            decimals: None,
            edit: plain.then(|| {
                let (lo, hi) = width_range(s);
                [lo + 2.0 * s.thickness, hi + 2.0 * s.thickness]
            }),
            dashed: false,
        };
        let depth = MeshDimension { id: "depth".into(), axis: Axis::Y, value: size(1), edit: None, ..width.clone() };
        vec![width, depth]
    }

    fn strip(&self, f: &Facts) -> Node {
        let revision = self.preview.as_deref().and_then(|k| u64::from_str_radix(k, 16).ok()).unwrap_or(0);
        let tile = |key: String, id: String, selected: bool, caption: String, detail: String| Node::MeshPicture {
            key,
            revision,
            width: Some(PART),
            id: Some(id),
            selected,
            caption: Some(caption),
            detail: Some(detail),
        };
        let weight = |g: f64| format!("{} g", num(g, 0));
        let mut tiles = vec![tile(
            "whole".into(),
            "part:all".into(),
            self.selected.is_none(),
            tr("Alles", "All").into(),
            weight(grams(&f.parts)),
        )];
        for (i, r) in f.parts.iter().enumerate() {
            let selected = self.selected == Some(i);
            tiles.push(tile(format!("part:{i}"), format!("part:{i}"), selected, part_name(&r.name), weight(r.grams)));
        }
        Node::Scroll { max_height: None, children: vec![Node::row(tiles)] }
    }

    // ---- the right side

    fn steps(&self, facts: Option<&Facts>) -> Node {
        let s = &self.state;
        let names = [tr("Bild", "Picture"), tr("Lampe", "Lamp"), tr("Lage", "Position"), tr("Drucken", "Print")];
        let pages = [self.picture_step(), self.lamp_step(), self.position_step(facts), self.print_step(facts)];
        let notes = self.notes(facts);
        let tabs = pages
            .into_iter()
            .enumerate()
            .map(|(i, page)| {
                let mut bar = Vec::new();
                if i > 0 {
                    bar.push(Node::button("step_back", tr("← Zurück", "← Back")));
                }
                if i < STEP_PRINT {
                    bar.push(Node::button("step_next", tf!("Weiter: {} →", "Next: {} →", names[i + 1])));
                }
                bar.push(Node::Spacer);
                bar.push(Node::Button {
                    id: "make".into(),
                    label: tr("Dateien erzeugen", "Make the files").into(),
                    primary: true,
                    enabled: self.ready(),
                });
                // A step the user has been through carries a tick, the one in front its number.
                let label = if i <= s.reached && i != s.step {
                    format!("✔ {}", names[i])
                } else {
                    format!("{} {}", i + 1, names[i])
                };
                let children = notes.iter().cloned().chain(page).collect();
                Tab {
                    label,
                    children: vec![
                        Node::Scroll { max_height: None, children },
                        Node::Separator,
                        small(self.summary(facts)),
                        Node::row(bar),
                    ],
                }
            })
            .collect();
        Node::Tabs { id: "step".into(), selected: s.step, tabs }
    }

    /// What is wrong with the lamp as it is, in every step.
    fn notes(&self, facts: Option<&Facts>) -> Vec<Node> {
        let mut out = Vec::new();
        let mut say = |level: Level, text: String| out.push(Node::Notice { level, text });
        if let Some((key, e)) = &self.failed
            && (key.is_empty() || self.stuck())
        {
            say(Level::Error, e.clone());
        }
        let Some(f) = facts else { return out };
        let share = |v: f64| num(v * 100.0, 0);
        match f.loose {
            0 => {}
            1 => say(
                Level::Warn,
                tr(
                    "1 Stück ist lose und fällt heraus. Stege halten es (Schritt 4).",
                    "1 bit is loose and would fall off. Bridges hold it (step 4).",
                )
                .into(),
            ),
            n => say(
                Level::Warn,
                tf!(
                    "{} Stücke sind lose und fallen heraus. Stege halten sie (Schritt 4).",
                    "{} bits are loose and would fall off. Bridges hold them (step 4).",
                    n
                ),
            ),
        }
        match f.weak {
            0 => {}
            1 => say(
                Level::Warn,
                tr(
                    "1 schweres Stück hängt an zu wenig. Mach die Stege breiter oder verlang weniger (Schritt 4), oder die Wand dicker.",
                    "1 heavy piece hangs on too little. Make the bridges wider or ask for less (step 4), or the wall thicker.",
                )
                .into(),
            ),
            n => say(
                Level::Warn,
                tf!(
                    "{} schwere Stücke hängen an zu wenig. Mach die Stege breiter oder verlang weniger (Schritt 4), oder die Wand dicker.",
                    "{} heavy pieces hang on too little. Make the bridges wider or ask for less (step 4), or the wall thicker.",
                    n
                ),
            ),
        }
        if f.out_of_reach > 0.01 {
            say(
                Level::Warn,
                tf!(
                    "{} % des Bildes liegen weiter außen, als die Lampe reicht. Mach es kleiner oder rück es zur Mitte (Schritt 3).",
                    "{} % of the picture is further out than the lamp can show. Make it smaller or move it in (step 3).",
                    share(f.out_of_reach)
                ),
            );
        }
        if f.lacks {
            say(
                Level::Warn,
                tr(
                    "Der Schrift fehlen Buchstaben aus deinem Text. Nimm eine andere oder deine eigene (Schritt 1).",
                    "The font lacks some letters of your text. Use another one or your own (step 1).",
                )
                .into(),
            );
        }
        if f.behind_base > 0.45 && !self.state.spec.pictured_cover() {
            say(
                Level::Warn,
                tf!(
                    "Die Lampe selbst verdeckt {} % des Bildes. Mach es größer oder verschieb es (Schritt 3).",
                    "The lamp itself covers {} % of the picture. Make it larger or move it (step 3).",
                    share(f.behind_base)
                ),
            );
        }
        for r in f.parts.iter().filter(|r| !r.fits) {
            say(
                Level::Warn,
                tf!(
                    "{} ist größer als das Druckbett ({}).",
                    "{} is larger than the printer's bed ({}).",
                    part_name(&r.name),
                    size3(r.size)
                ),
            );
        }
        if f.text {
            say(
                Level::Warn,
                tr(
                    "Der Text in diesem SVG fehlt. Wandle ihn im Zeichenprogramm in Pfade um.",
                    "The text in this SVG is missing. Convert it to paths in your drawing program.",
                )
                .into(),
            );
        }
        out
    }

    fn summary(&self, facts: Option<&Facts>) -> String {
        let s = &self.state;
        let name = file_name(&self.project().title());
        let place = match s.place {
            Place::Inbox => tr("den Eingang", "the inbox").to_owned(),
            Place::Folder => format!("Shadowgrove/{name}"),
            Place::Chosen => match &s.target_label {
                Some(l) => format!("{l}/{name}"),
                None => tr("einen Ordner, den du gleich wählst", "a folder you choose next").into(),
            },
        };
        let Some(f) = facts else { return tf!("Legt die Dateien in {}.", "Puts the files into {}.", place) };
        let parts: Vec<_> = f.parts.iter().filter(|r| r.shade || !(s.only_shade && s.spec.magnets)).cloned().collect();
        let list = if s.no_list { "" } else { tr(", mit Druckliste", ", with a print list") };
        let mut text = tf!(
            "Legt {} Teile in {}: höchstens {} g{}.",
            "Puts {} parts into {}: {} g at most{}.",
            parts.len(),
            place,
            num(grams(&parts), 0),
            list
        );
        match f.bridges - f.braces {
            0 => {}
            1 => text += tr(" 1 Steg hält lose Stücke.", " 1 bridge holds loose bits."),
            n => text += &tf!(" {} Stege halten lose Stücke.", " {} bridges hold loose bits.", n),
        }
        match f.braces {
            0 => {}
            1 => text += tr(" 1 weiterer Steg trägt mit.", " 1 more bar shares the weight."),
            n => text += &tf!(" {} weitere Stege tragen mit.", " {} more bars share the weight.", n),
        }
        text
    }

    /// A small picture of a picture.
    fn tile(&self, source: &Source) -> String {
        if let Source::Pattern(p) = source {
            return base64(tile_of(kind_id(p.kind)));
        }
        let draw = |r: Rc<picture::Read>| base64(&picture::tile(&r.picture, 160, 120));
        let Some(read) = source.quick() else {
            return source.shown().map_or_else(|| base64(tile_of("own")), draw);
        };
        let mut tiles = self.tiles.borrow_mut();
        if tiles.len() > 50 {
            tiles.clear();
        }
        tiles.entry(json!(source).to_string()).or_insert_with(|| draw(read)).clone()
    }

    /// All pictures of the lamp, when there are several, and what can be done with the chosen one.
    fn pile(&self) -> Vec<Node> {
        let s = &self.state;
        let (at, last) = (s.pile.below, s.pile.others.len());
        let button = |id: &str, label: &str, enabled: bool| Node::Button {
            id: id.into(),
            label: label.into(),
            primary: false,
            enabled,
        };
        let more = last + 1 < layers::MOST;
        let mut buttons = vec![
            button("add", tr("+ Bild dazu …", "+ Add a picture …"), more),
            button("add_text", tr("+ Text dazu", "+ Add text"), more),
        ];
        let mut out = Vec::new();
        if last > 0 {
            out.push(strong(tr("Bilder auf der Lampe", "Pictures on the lamp")));
            let tile = |(i, l): (usize, &Layer)| Node::Image {
                data: self.tile(&l.source),
                mime: "image/png".into(),
                width: Some(PART),
                alt: Some(l.source.label()),
                id: Some(format!("layer:{i}")),
                selected: i == at,
                caption: Some(l.source.label()),
            };
            out.push(Node::row(s.all().iter().enumerate().map(tile).collect()));
            buttons.extend([
                button("down", tr("← Nach hinten", "← Further back"), at > 0),
                button("up", tr("Nach vorn →", "Further front →"), at < last),
                button("remove", tr("Entfernen", "Remove"), true),
            ]);
        }
        out.push(Node::row(buttons));
        if last > 0 {
            out.push(small(tr(
                "Klick eins an, um es zu bearbeiten. Links liegt das hinterste. Zusammen werden sie ein Schatten.",
                "Click one to work on it. The one on the left lies furthest back. Together they become one shadow.",
            )));
        } else {
            out.push(small(tr(
                "Mehrere Bilder und Texte werden zusammen ein Schatten.",
                "Several pictures and texts become one shadow together.",
            )));
        }
        out.push(Node::Separator);
        out
    }

    fn picture_step(&self) -> Vec<Node> {
        let s = &self.state;
        let tile = |data: String, id: String, alt: &str, caption: &str, selected: bool| Node::Image {
            data,
            mime: "image/png".into(),
            width: Some(TILE),
            alt: Some(alt.into()),
            id: Some(id),
            selected,
            caption: Some(caption.into()),
        };
        let own = matches!(s.source, Source::Image { .. });
        let text = matches!(s.source, Source::Text { .. });
        let mine = if own { self.tile(&s.source) } else { base64(tile_of("own")) };
        let words = if text { self.tile(&s.source) } else { self.tile(&Source::text("Abc", Font::Script)) };
        let mut tiles = vec![
            tile(
                mine,
                "own".into(),
                tr("Eigenes Bild wählen", "Choose a picture of your own"),
                tr("Eigenes Bild …", "Your picture …"),
                own,
            ),
            tile(
                words,
                "write".into(),
                tr("Namen oder Text schreiben", "Write a name or a text"),
                tr("Dein Text", "Your text"),
                text,
            ),
        ];
        tiles.extend(KINDS.iter().map(|&k| {
            let selected = matches!(&s.source, Source::Pattern(p) if p.kind == k);
            tile(base64(tile_of(kind_id(k))), format!("kind:{}", kind_id(k)), kind_name(k), kind_name(k), selected)
        }));
        let shown = s.source.shown();
        let mut out = self.pile();
        out.push(strong(if s.pile.others.is_empty() {
            tr("Was der Schatten zeigt", "What the shadow shows")
        } else {
            tr("Das gewählte Bild", "The chosen picture")
        }));
        out.push(Node::row(tiles));
        let mut rows = Vec::new();
        match &s.source {
            Source::Image { name, .. } => {
                rows.push(row(
                    tr("Datei", "File"),
                    Node::row(vec![Node::label(name), Node::button("own", tr("Anderes …", "Another …"))]),
                ));
                rows.push(row(
                    "",
                    small(tr(
                        "Dunkle Flächen werden Schatten. Am besten wirken kräftige, zusammenhängende Umrisse.",
                        "Dark areas become shadow. Bold, connected outlines work best.",
                    )),
                ));
            }
            Source::Pattern(p) => {
                rows.push(row(
                    tr("Wie viel", "How much"),
                    Node::Slider {
                        id: "detail".into(),
                        value: p.detail * 100.0,
                        min: 0.0,
                        max: 100.0,
                        step: Some(5.0),
                        enabled: true,
                    },
                ));
                rows.push(row(tr("Zufall", "Chance"), Node::button("another", tr("↻ Ein anderes", "↻ Another one"))));
            }
            Source::Text { text, font, own } => {
                rows.push(row(
                    tr("Dein Text", "Your text"),
                    Node::TextInput {
                        id: "words".into(),
                        value: text.clone(),
                        hint: None,
                        multiline: true,
                        enabled: true,
                        live: false,
                    },
                ));
                let names = [
                    tr("Schlicht", "Simple"),
                    tr("Rund", "Round"),
                    tr("Handschrift", "Handwritten"),
                    tr("Elegant", "Elegant"),
                    tr("Schablone", "Stencil"),
                ];
                let mut options = choices(Font::ALL.iter().zip(names).map(|(f, name)| (f.1, name)));
                let mut selected = font.id();
                if let Some(own) = own {
                    options.push(Choice { value: "own".into(), label: own.name.clone() });
                    selected = "own";
                }
                rows.push(row(
                    tr("Schrift", "Font"),
                    Node::row(vec![
                        Node::Select { id: "font".into(), options, selected: selected.into(), enabled: true },
                        Node::button("font_file", tr("Eigene …", "Your own …")),
                    ]),
                ));
                rows.push(row(
                    "",
                    small(tr(
                        "Eine eigene Schrift kommt als TTF- oder OTF-Datei. Sie wird mit dem Projekt gespeichert.",
                        "A font of your own comes as a TTF or OTF file. It is saved with the project.",
                    )),
                ));
            }
        }
        if shown.is_some_and(|r| r.uneven) {
            let as_drawn = matches!(s.source, Source::Image { as_drawn: true, .. });
            rows.push(row(
                tr("Form", "Shape"),
                check("even", tr("Ganz gleichmäßig machen", "Make it perfectly even"), !as_drawn),
            ));
            rows.push(row(
                "",
                small(tr(
                    "Das Bild wiederholt sich um seine Mitte. Kleine Fehler der Zeichnung werden ausgeglichen, damit auch die Stege gleichmäßig werden.",
                    "This picture repeats round its middle. Small flaws in the drawing are evened out, so the bridges come out even too.",
                )),
            ));
        }
        if s.pile.below > 0 {
            let names = [
                tr("Schatten dazu", "Add shadow"),
                tr("Licht dazu", "Add light"),
                tr("Ausstanzen", "Cut out"),
                tr("Nur eins", "Either one"),
                tr("Verdecken", "Cover it"),
            ];
            let ways: Vec<_> = Joins::ALL.iter().zip(names).map(|(j, name)| (j.1, name)).collect();
            rows.push(row(tr("Mit dem dahinter", "With what is behind"), radio("joins", &ways, s.pile.joins.id())));
            rows.push(row(
                "",
                small(match s.pile.joins {
                    Joins::Adds => tr("Dunkel, wo eins von beiden dunkel ist.", "Dark where either of them is dark."),
                    Joins::Lights => tr(
                        "Hell, wo eins von beiden hell ist: für helle Bilder auf dunkler Wand.",
                        "Light where either of them is light: for light pictures on a dark wall.",
                    ),
                    Joins::Cuts => tr(
                        "Seine dunklen Teile werden hell im Schatten dahinter.",
                        "Its dark parts become light in the shadow behind it.",
                    ),
                    Joins::Either => tr(
                        "Dunkel, wo nur eins von beiden dunkel ist. Wo es beide sind, kommt Licht durch.",
                        "Dark where only one of them is dark. Where both are, light comes through.",
                    ),
                    Joins::Covers => {
                        tr("In seinem Rahmen zählt nur dieses Bild.", "Inside its frame only this picture counts.")
                    }
                }),
            ));
        }
        let (spec, p) = (&s.spec, &s.spec.placement);
        let surround = s.surround();
        rows.push(row(
            tr("Licht", "Light"),
            check("invert", tr("Hell und dunkel tauschen", "Swap light and dark"), p.invert),
        ));
        rows.push(row(
            "",
            check("surround", tr("Alles um das Bild herum abdunkeln", "Darken all round the picture"), surround),
        ));
        // Dark all round the picture includes it.
        if spec.mode != Mode::Ceiling && !surround {
            rows.push(row(
                "",
                check("blackout", tr("Licht nur durch das Bild", "Light only through the picture"), spec.blackout),
            ));
            if spec.blackout {
                rows.push(row(
                    "",
                    small(tr(
                        "Der Schirm geht über die LED hinaus. Dünne Pfosten in den Ecken halten den oberen Rand.",
                        "The shade goes on up past the LED. Thin posts in the corners hold its upper edge.",
                    )),
                ));
            }
        }
        rows.push(row(
            tr("Name", "Name"),
            Node::TextInput {
                id: "name".into(),
                value: s.name.clone(),
                hint: Some(Project { name: String::new(), ..self.project() }.title()),
                multiline: false,
                enabled: true,
                live: false,
            },
        ));
        rows.push(row(
            "",
            small(tr("So heißen der Ordner und die Dateien.", "The folder and the files get this name.")),
        ));
        out.push(Node::Separator);
        out.push(form("picture", rows));
        out
    }

    fn lamp_step(&self) -> Vec<Node> {
        let s = &self.state;
        let spec = &s.spec;
        let ceiling = spec.mode == Mode::Ceiling;
        let mode = match spec.mode {
            Mode::Wall => "wall",
            Mode::Corner => "corner",
            Mode::Ceiling => "ceiling",
        };
        let mut place = vec![row(
            tr("Schatten", "Shadow"),
            radio(
                "mode",
                &[
                    ("wall", tr("An der Wand", "On the wall")),
                    ("corner", tr("In der Ecke", "In a corner")),
                    ("ceiling", tr("An der Decke", "On the ceiling")),
                ],
                mode,
            ),
        )];
        match spec.mode {
            Mode::Wall => {}
            Mode::Corner => {
                place.push(row(tr("Blick aus", "You look from"), self.number("viewer")));
                place.push(row(
                    "",
                    small(tr(
                        "Von der Ecke bis zu deinem Auge: Von dort sieht das Bild auf beiden Wänden richtig aus.",
                        "From the corner to your eye: from there the picture looks right on both walls.",
                    )),
                ));
            }
            Mode::Ceiling => {
                place.push(row(tr("Raumhöhe", "Room height"), self.number("ceiling")));
                place.push(row("", small(tr("Vom Tisch bis zur Decke.", "From the table to the ceiling."))));
            }
        }
        let sides = if spec.pointed { "diamond".into() } else { spec.sides.to_string() };
        let shapes = [
            ("4", tr("Quadratisch", "Square")),
            ("diamond", tr("Raute", "Diamond")),
            ("0", tr("Rund", "Round")),
            ("3", tr("3 Seiten", "3 sides")),
            ("5", tr("5 Seiten", "5 sides")),
            ("6", tr("6 Seiten", "6 sides")),
            ("7", tr("7 Seiten", "7 sides")),
            ("8", tr("8 Seiten", "8 sides")),
        ];
        let mut shape = vec![row(
            tr("Form", "Shape"),
            Node::Select { id: "sides".into(), options: choices(shapes), selected: sides, enabled: true },
        )];
        if spec.cornered() && spec.round() {
            shape.push(row(
                "",
                small(tr(
                    "Ein runder Schirm besteht hier aus zwei Hälften. Druck sie mit adaptiver Schichthöhe. Bei aufwendigen Bildern helfen Stützen.",
                    "A round shade comes in two halves here. Print them with adaptive layer height. Supports help with complex pictures.",
                )),
            ));
        }
        let regular = spec.regular() && !s.free;
        if regular {
            shape.push(row(tr("Breite", "Width"), self.number("width")));
        } else {
            shape.push(row(tr("Breite", "Width"), self.number("free_width")));
            let high = if ceiling { tr("Tiefe", "Depth") } else { tr("Höhe", "Height") };
            shape.push(row(high, self.number("free_height")));
        }
        shape.push(row("", check("regular", tr("Form bleibt regelmäßig", "Keep the shape regular"), regular)));
        if ceiling {
            shape.push(row(tr("Schirmhöhe", "Shade height"), self.number("disc_height")));
        }
        shape.push(row(
            match spec.mode {
                Mode::Ceiling => tr("Höhe der LED", "LED height"),
                Mode::Corner => tr("LED zur Ecke", "LED to corner"),
                Mode::Wall => tr("LED zur Wand", "LED to wall"),
            },
            self.number("led_height"),
        ));
        if !ceiling {
            if spec.mode == Mode::Wall && !spec.round() && spec.hidden == 0.0 {
                shape.push(row(
                    tr("Druck", "Printed"),
                    check(
                        "one_piece",
                        tr("Schirm in einem Stück, mit Stützen", "Shade in one piece, with supports"),
                        spec.one_piece,
                    ),
                ));
            }
            let flat = spec.mode == Mode::Corner || !spec.one_piece && spec.hidden == 0.0;
            if flat && !spec.round() {
                shape.push(row(
                    tr("Zahlen", "Numbers"),
                    check("side_numbers", tr("Seiten innen nummerieren", "Number the sides inside"), spec.side_numbers),
                ));
            }
            if spec.mode == Mode::Wall {
                shape.push(row(tr("Versteckt", "Hidden"), self.number("hidden")));
                shape.push(row(
                    "",
                    small(tr(
                        "Faltet den Schirm, bis man das Bild nur noch im Schatten sieht. Braucht Stützen.",
                        "Folds the shade until only the shadow shows the picture. Needs supports.",
                    )),
                ));
            }
        }
        let star = spec.led_kind == LedKind::Star;
        let (cells, powers): (_, &[_]) = if star {
            let cells = if spec.cells == Cells::Aa { "aa" } else { "aaa" };
            (cells, &[("aaa", "3 × AAA"), ("aa", "3 × AA"), ("usb_c", "USB-C")])
        } else {
            ("battery", &[("battery", "2 × AA"), ("usb_c", "USB-C")])
        };
        let usb = spec.power == Power::UsbC;
        let mut parts = vec![row(tr("Strom", "Power"), radio("power", powers, if usb { "usb_c" } else { cells }))];
        if star {
            parts.push(row(
                "",
                small(if usb {
                    tr(
                        "Der Stern braucht einen zweiten Widerstand, 47 Ω, sonst würde er seine Halterung schmelzen.",
                        "The star needs a second resistor, 47 Ω, or it would melt its holder.",
                    )
                } else {
                    tr(
                        "Der Stern braucht drei Batterien und einen zweiten Widerstand, 33 Ω. AA halten mehr als doppelt so lange wie AAA, aber ihr Halter macht die Lampe breiter.",
                        "The star needs three cells, and a second resistor, 33 Ω. AA cells last more than twice as long as AAA, but their holder makes the lamp wider.",
                    )
                }),
            ));
        }
        if spec.power == Power::UsbC {
            parts.extend(self.socket());
        }
        parts.extend([
            row(
                "LED",
                radio(
                    "led_kind",
                    &[("hat", "5 mm"), ("star", tr("1-W-Stern", "1 W star"))],
                    if spec.led_kind == LedKind::Star { "star" } else { "hat" },
                ),
            ),
            row(
                "",
                small(if spec.led_kind == LedKind::Star {
                    tr(
                        "Eine LED auf einer 20 mm breiten Sternplatine mit eigenem Widerstand (6R8). Heller, mit kleinerem Leuchtpunkt.",
                        "An LED on a star-shaped board, 20 mm wide, with its own resistor (6R8). Brighter, with a smaller spot.",
                    )
                } else {
                    tr("Eine weit strahlende LED mit zwei Beinchen.", "A wide-angle \"straw hat\" LED with two legs.")
                }),
            ),
        ]);
        parts.extend(self.switch());
        parts.push(row(
            tr("Magnete", "Magnets"),
            check("magnets", tr("Schirme lassen sich wechseln", "Shades can be swapped"), spec.magnets),
        ));
        if spec.magnets {
            parts.push(row(
                "",
                check(
                    "frame_tabs",
                    tr("Klebelaschen am Magnetrahmen", "Glue tabs on the magnet frame"),
                    spec.frame_tabs,
                ),
            ));
            if spec.frame_tabs {
                parts.push(row(tr("Laschenhöhe", "Tab height"), self.number("tab_height")));
                parts.push(row(tr("Laschenbreite", "Tab width"), self.number("tab_width")));
                parts.push(row(tr("Laschendicke", "Tab thickness"), self.number("tab_thickness")));
                parts.push(row(
                    "",
                    small(tr(
                        "Was von den 3,4 mm des Rahmens übrig ist, wird eine Schräge am Fuß der Laschen.",
                        "What is left of the frame's 3.4 mm becomes a chamfer at the foot of the tabs.",
                    )),
                ));
            }
        }
        if !ceiling {
            parts.push(row(
                tr("Klares Rohr", "Clear tube"),
                check(
                    "clear_tube",
                    tr("Hält die LED statt zweier Arme", "Holds the LED instead of two arms"),
                    spec.clear_tube,
                ),
            ));
            if spec.clear_tube {
                let across =
                    vec![Node::label("Ø"), self.number("tube_outer"), Node::label("/"), self.number("tube_inner")];
                parts.push(row(tr("Außen / innen", "Outside / inside"), Node::row(across)));
                parts.push(row(tr("Rohrlänge", "Tube length"), self.number("tube_length")));
                parts.push(row(
                    "",
                    small(tr(
                        "Gekauftes Acrylrohr, wirft keine Streifen in den Schatten. Unten steckt es 5 mm im Fuß, oben liegt der LED-Halter mit einem Rand auf: dort kommt der Kleber hin.",
                        "A bought acrylic tube, throws no stripes into the shadow. Its foot holds 5 mm of it, the LED holder rests on its upper edge with a rim: the glue goes there.",
                    )),
                ));
            }
        }
        if !ceiling && (spec.placement.layout == Layout::Flat || !s.pile.others.is_empty()) {
            let (id, note) = match spec.cover_picture {
                CoverPicture::None => (
                    "none",
                    tr(
                        "Was die Lampe vom Bild verdeckt, kann auf ihrem Deckel stehen.",
                        "What the lamp hides of the picture can be on its cover.",
                    ),
                ),
                CoverPicture::Inlay => (
                    "inlay",
                    tr(
                        "Lade Deckel und Deckelbild im Slicer zusammen als ein Objekt mit zwei Teilen.",
                        "Load cover and cover picture together in the slicer, as one object with two parts.",
                    ),
                ),
                CoverPicture::Glued => (
                    "glued",
                    tr(
                        "Einzeln gedruckt und in flache Taschen im Deckel geklebt.",
                        "Printed on their own and glued into shallow pockets in the cover.",
                    ),
                ),
            };
            parts.push(row(
                tr("Bild am Deckel", "On the cover"),
                radio(
                    "cover_picture",
                    &[
                        ("none", tr("Ohne", "Plain")),
                        ("inlay", tr("Zweifarbig", "Two colours")),
                        ("glued", tr("Aufgeklebt", "Glued on")),
                    ],
                    id,
                ),
            ));
            parts.push(row("", small(note)));
            if spec.cover_picture == CoverPicture::Inlay {
                parts.push(row(tr("Wie tief", "How deep"), self.number("cover_depth")));
                parts.push(row(
                    "",
                    small(tr(
                        "Bei deckendem Filament reichen 0,6 mm. Lichtdurchlässiges und Leuchtfilament brauchen mehr. 3,2 mm gehen ganz durch.",
                        "0.6 mm does for a dense filament. One that lets light through or glows needs more. 3.2 mm is right through.",
                    )),
                ));
                let label = tr("Bild auch auf der Kappe in der Mitte", "Picture on the cap in the middle too");
                parts.push(row("", check("cap_picture", label, spec.cap_picture)));
            }
        }
        let mut out = vec![form("place", place), strong(tr("Schirm", "Shade")), form("shape", shape)];
        if s.more {
            if spec.magnets {
                let size = vec![Node::label("Ø"), self.number("magnet_d"), Node::label("×"), self.number("magnet_h")];
                parts.push(row(tr("Magnetgröße", "Magnet size"), Node::row(size)));
            }
            if spec.led_kind == LedKind::Hat {
                parts.push(row(tr("LED-Größe", "LED size"), Node::row(vec![Node::label("Ø"), self.number("led_d")])));
            }
            parts.push(row(tr("Leuchtpunkt", "Glowing spot"), self.number("led_spot")));
            parts.push(row(
                "",
                small(tr(
                    "Der gelbe Punkt in der LED, nur für die Vorschau. Kleiner macht den Schatten schärfer.",
                    "The yellow spot in the LED, only for the preview. Smaller makes the shadow sharper.",
                )),
            ));
            parts.push(row(tr("Wandstärke", "Wall thickness"), self.number("thickness")));
            if !ceiling {
                parts.push(row(tr("Schirmhöhe", "Shade height"), self.number("reach")));
                parts.push(row(
                    "",
                    small(tr(
                        "Anteil vom Abstand der LED. Höher reicht weiter, der Schatten wird außen weicher.",
                        "Share of the LED's distance. Taller reaches further, with a softer shadow far out.",
                    )),
                ));
            }
        }
        out.extend([strong(tr("Sockel", "Base")), form("base", parts)]);
        out.push(Node::button("more", if s.more { tr("▾ Weniger", "▾ Less") } else { tr("▸ Mehr", "▸ More") }));
        out.push(Node::Separator);
        out.push(Node::button("reset", tr("Auf Standard zurücksetzen", "Reset to defaults")));
        out.push(small(tr(
            "Alle Einstellungen der Lampe, wie am Anfang. Deine Bilder bleiben.",
            "All settings of the lamp, as at the start. Your pictures stay.",
        )));
        out
    }

    /// Half the width and height of the wall the canvas shows, in mm.
    fn extent(&self) -> (f64, f64) {
        // From the settings alone, not from the preview: the scale must hold still during a drag.
        let s = &self.project().spec;
        let half = s.size()[0].max(s.size()[1]) / 2.0;
        let r = match s.mode {
            Mode::Ceiling => (half - RIM) * (s.ceiling - s.led_height) / (s.disc_height - s.led_height),
            // Where the light ends to both sides, and some room to drag.
            Mode::Corner => s.seen(s.led_height, 0.0)[0] * 1.2,
            Mode::Wall => half / (1.0 - s.reach),
        };
        // Wide and low, so the fields below stay in sight.
        (r * 2.0, r * 1.05)
    }

    /// The wall with the pictures as they are wished for; the 3D view shows what the lamp makes of them.
    fn canvas(&self, facts: Option<&Facts>) -> Node {
        let project = self.project();
        let s = &project.spec;
        let all = project.all();
        let g = Ground::of(s);
        let ground = g.inner;
        let several = all.len() > 1;
        let p = &s.placement;
        // One picture is only read again when it looks different, several are put together anew.
        let key = if several {
            json!([all, s.mode, g.inner, g.middle, g.reach])
        } else {
            json!([all[0].source, p.invert, p.threshold, p.smooth, p.layout, p.surround])
        }
        .to_string();
        let mut drawn = self.drawn.borrow_mut();
        if drawn.as_ref().is_none_or(|d| d.0 != key) {
            let read = all.iter().all(|l| l.source.quick().is_some());
            *drawn = read.then(|| project.whole(layers::QUICK).ok()).flatten().map(|(spec, r)| {
                let p = spec.placement;
                (key, r.picture.prepared(&p), p)
            });
        }
        let (rx, ry) = self.extent();
        let mut shapes = Vec::new();
        let none = || Stroke { width: 0.0, color: "#00000000".into() };
        let box_of = |x: f64, y: f64, w: f64, h: f64, fill: &str| Shape::Rect {
            x: x as f32,
            y: y as f32,
            w: w as f32,
            h: h as f32,
            fill: Some(fill.into()),
            stroke: none(),
            id: None,
        };
        if let Some((_, pic, whole)) = drawn.as_ref() {
            let p = if several { whole } else { p };
            const COLS: usize = 400;
            let cell = 2.0 * rx / COLS as f64;
            let rows = (2.0 * ry / cell).ceil() as usize;
            let dark = |i: usize, j: usize| {
                let (x, y) = ((i as f64 + 0.5) * cell - rx, ry - (j as f64 + 0.5) * cell);
                if s.mode == Mode::Ceiling && p.layout == Layout::Ring {
                    // Everything grows inwards from the rim.
                    let r = x.hypot(y).max(1e-9);
                    let k = (2.0 * ground - r).max(0.0) / r;
                    return r > ground || pic.wanted(p, ground, x * k, y * k) > 0.5;
                }
                pic.wanted(p, ground, x, y) > 0.5
            };
            // Dark runs of a row; one that goes on below as it is grows instead of a new one.
            let mut open: Vec<[usize; 3]> = Vec::new();
            for j in 0..=rows {
                let mut next = Vec::new();
                let mut i = 0;
                while j < rows && i < COLS {
                    let from = i;
                    while i < COLS && dark(i, j) {
                        i += 1;
                    }
                    if i > from {
                        let since = open.iter().position(|o| o[0] == from && o[1] == i).map(|k| open.swap_remove(k)[2]);
                        next.push([from, i, since.unwrap_or(j)]);
                    }
                    i += 1;
                }
                for [a, b, since] in std::mem::replace(&mut open, next) {
                    let (w, h) = ((b - a) as f64 * cell, (j - since) as f64 * cell);
                    // A little over the edge, or seams of light show between the rows.
                    shapes.push(box_of(a as f64 * cell, since as f64 * cell, w, h + cell * 0.35, SHADOW));
                }
            }
        }
        let at_wall = |[x, y]: [f64; 2]| [(x + rx) as f32, (ry - y) as f32];
        if s.mode == Mode::Corner {
            // Where the walls meet.
            let stroke = Stroke { width: 2.0, color: "#8a6f45".into() };
            shapes.push(Shape::Line { points: vec![at_wall([0.0, ry]), at_wall([0.0, -ry])], stroke });
        }
        if let Some(f) = facts.filter(|f| f.reach.len() > 2) {
            let mut reach: Vec<_> =
                f.reach.iter().map(|&[x, y]| at_wall([x.clamp(-rx, rx), y.clamp(-ry, ry)])).collect();
            reach.push(reach[0]);
            shapes.push(Shape::Line { points: reach, stroke: Stroke { width: 2.0, color: "#e07a2f".into() } });
        }
        let lamp = match facts.filter(|f| f.dead_zone.len() > 2) {
            Some(f) => f.dead_zone.iter().map(|&p| at_wall(p)).collect(),
            None => Vec::new(),
        };
        if !lamp.is_empty() {
            let stroke = Stroke { width: 1.5, color: "#c9bfae".into() };
            shapes.push(Shape::Polygon { points: lamp, fill: Some("#6d6459".into()), stroke });
        }
        if several {
            // The chosen one last, above the others.
            let (at, tall) = (self.state.pile.below, |l: &Layer| l.source.shown().map_or(1.0, |r| r.tall()));
            for i in (0..all.len()).filter(|&i| i != at).chain([at]) {
                let p = &all[i].placement.on;
                if p.layout == Layout::Flat {
                    let (width, color) = if i == at { (3.0, CHOSEN) } else { (1.0, "#a08a63") };
                    let mut points: Vec<_> = layers::frame(p, tall(&all[i])).into_iter().map(at_wall).collect();
                    points.push(points[0]);
                    shapes.push(Shape::Line { points, stroke: Stroke { width, color: color.into() } });
                }
            }
        }
        Node::Canvas(Canvas {
            id: "wall".into(),
            width: (2.0 * rx) as f32,
            height: (2.0 * ry) as f32,
            shapes,
            interactive: true,
            background: Some(WALL.into()),
        })
    }

    fn position_step(&self, facts: Option<&Facts>) -> Vec<Node> {
        let p = &self.state.spec.placement;
        let ring = p.layout == Layout::Ring;
        let help = if ring {
            tr(
                "Zieh das Bild um die Lampe. Grau: die Lampe. Orange: so weit reicht sie.",
                "Drag the picture round the lamp. Grey: the lamp. Orange: how far it reaches.",
            )
        } else {
            tr(
                "Zieh das Bild an seinen Platz. Grau: die Lampe. Orange: so weit reicht sie.",
                "Drag the picture into place. Grey: the lamp. Orange: how far it reaches.",
            )
        };
        let mut rows = vec![row(
            tr("Bild liegt", "The picture"),
            radio(
                "layout",
                &[
                    ("flat", tr("Auf der Wand", "Lies on the wall")),
                    ("ring", tr("Rund um die Lampe", "Runs round the lamp")),
                ],
                if ring { "ring" } else { "flat" },
            ),
        )];
        if ring {
            rows.push(row(tr("Höhe", "Height"), self.number("ring_height")));
            rows.push(row(tr("Wie oft", "How often"), self.number("ring_repeat")));
        } else {
            rows.push(row(tr("Breite", "Width"), self.number("size")));
            rows.push(row(
                tr("Mitte", "Middle"),
                Node::row(vec![
                    self.number("x"),
                    Node::label("×"),
                    self.number("y"),
                    Node::button("centre", tr("↺ Zur Lampe", "↺ To the lamp")),
                ]),
            ));
        }
        rows.push(row(tr("Drehung", "Turn"), self.number("rotation")));
        rows.push(row(tr("Dunkel ab", "Dark from"), self.number("threshold")));
        rows.push(row(tr("Glätten", "Smooth"), self.number("smooth")));
        rows.push(row(
            "",
            small(tr(
                "Für Fotos und Scans: ab wie viel Schwarz es Schatten wird, und wie rund die Umrisse.",
                "For photos and scans: how black becomes shadow, and how round the outlines get.",
            )),
        ));
        let mut out = vec![self.canvas(facts), small(help)];
        if !self.state.pile.others.is_empty() {
            out.push(small(tr(
                "Klick ein Bild an, um es zu bearbeiten: Das gewählte hat den blauen Rahmen.",
                "Click a picture to work on it: the chosen one has the blue frame.",
            )));
        }
        out.push(form("position", rows));
        out
    }

    /// Which USB-C socket: one that is easy to buy, or its measures.
    fn socket(&self) -> Vec<FormRow> {
        let s = &self.state.spec;
        let board = s.usb_mount == UsbMount::Board;
        let rest = if board { [s.usb_length, 0.0] } else { [s.usb_height, s.usb_thickness] };
        let is = SOCKETS.iter().find(|p| p.3 == s.usb_mount && p.4 == [s.usb_width, rest[0], rest[1]]);
        let options: Vec<_> = SOCKETS.iter().map(|p| (p.0, tr(p.1, p.2))).collect();
        let mut rows = vec![
            row(tr("Buchse", "Socket"), radio("usb", &options, is.map_or("", |p| p.0))),
            row(
                "",
                small(if board {
                    tr(
                        "Die Platine wird im Sockel auf eine Bank geklebt. Eine andere? Nimm die Art, die so aussieht, und stell ihre Maße ein.",
                        "The board is glued onto a bench in the base. Another one? Pick the kind that looks like yours, then set its measures.",
                    )
                } else {
                    tr(
                        "Die Platte wird von oben in einen Schlitz geschoben, ohne Schrauben. Eine andere? Stell ihre Maße ein.",
                        "The plate slides into a slot from above, no screws needed. Another one? Set its measures.",
                    )
                }),
            ),
            row(tr("Ihre Breite", "Its width"), self.number("usb_width")),
        ];
        if board {
            rows.push(row(tr("Ihre Länge", "Its length"), self.number("usb_length")));
        } else {
            rows.push(row(tr("Ihre Höhe", "Its height"), self.number("usb_height")));
            rows.push(row(tr("Ihre Dicke", "Its thickness"), self.number("usb_thickness")));
        }
        rows
    }

    fn switch(&self) -> Vec<FormRow> {
        let s = &self.state.spec;
        let slot = s.switch_kind == SwitchKind::Slot;
        let kinds = [("button", tr("Rund", "Round")), ("slot", tr("Rechteckig", "Rectangular"))];
        let mut rows =
            vec![row(tr("Schalter", "Switch"), radio("switch_kind", &kinds, if slot { "slot" } else { "button" }))];
        if slot {
            rows.push(row(
                tr("Ausschnitt", "Cutout"),
                Node::row(vec![self.number("slot_width"), Node::label("×"), self.number("slot_height")]),
            ));
            rows.push(row(tr("Sein Rand", "Its edge"), self.number("slot_rim")));
            rows.push(row(
                "",
                small(tr(
                    "Wird in die Wand gedrückt und rastet ein, z. B. ein Wippschalter. Miss deinen nach: Breite und Höhe dessen, was in die Wand geht, und wie weit der Rand auf jeder Seite übersteht.",
                    "Pushed into the wall, where it clicks in, such as a rocker switch. Measure yours: width and height of what goes into the wall, and how far its edge stands over on each side.",
                )),
            ));
        } else {
            let usual = [("6", "6 mm"), ("12", "12 mm"), ("16", "16 mm"), ("19", "19 mm"), ("22", "22 mm")];
            rows.push(row(tr("Üblich", "Usual"), radio("switch", &usual, &s.switch_hole.to_string())));
            rows.push(row(tr("Sein Loch", "Its hole"), Node::row(vec![Node::label("Ø"), self.number("switch_hole")])));
            rows.push(row(tr("Sein Kopf", "Its head"), Node::row(vec![Node::label("Ø"), self.number("switch_head")])));
            rows.push(row(
                "",
                small(tr(
                    "Ein Drucktaster, der gedrückt bleibt, oder ein kleiner Kippschalter (meist 5 oder 6 mm). Miss den Kopf nach: Der Schirm bekommt eine Öffnung dieser Größe.",
                    "A push button that stays in, or a small toggle switch (mostly 5 or 6 mm). Measure its head: the shade gets an opening of this size.",
                )),
            ));
        }
        rows
    }

    fn print_step(&self, facts: Option<&Facts>) -> Vec<Node> {
        let s = &self.state;
        let spec = &s.spec;
        let (printer, bed) = self.ctx.printer(s.printer.as_deref());
        let mut rows = Vec::new();
        if self.ctx.info.printers.is_empty() {
            rows.push(row(tr("Drucker", "Printer"), Node::label(size3(bed))));
        } else {
            let options =
                self.ctx.info.printers.iter().map(|p| Choice { value: p.name.clone(), label: p.name.clone() });
            rows.push(row(
                tr("Drucker", "Printer"),
                Node::Select { id: "printer".into(), options: options.collect(), selected: printer, enabled: true },
            ));
            rows.push(row("", small(tf!("Druckraum {}", "Build volume {}", size3(bed)))));
        }
        rows.push(row(tr("Dünnste Linie", "Thinnest line"), self.number("min_width")));
        rows.push(row(
            tr("Stege", "Bridges"),
            check("bridges", tr("Halten lose Stücke", "Hold loose pieces"), spec.bridges),
        ));
        if spec.bridges {
            rows.push(row(tr("Breitester Steg", "Widest bridge"), self.number("bridge_width")));
            rows.push(row(
                "",
                small(tr(
                    "Ein Steg ist erst so schmal wie die dünnste Linie und wird nur dort breiter, wo ein Teil es braucht.",
                    "A bridge starts as narrow as the thinnest line and only gets wider where a piece needs it.",
                )),
            ));
            rows.push(row(
                tr("Schwere Stücke", "Heavy pieces"),
                check("braces", tr("Bekommen zusätzliche Stege", "Get extra bars"), spec.braces),
            ));
            if spec.braces {
                rows.push(row(tr("Müssen halten", "Must hold"), self.number("load")));
                rows.push(row(
                    "",
                    small(tr(
                        "So oft ihr eigenes Gewicht. Weniger: weniger Stege. Mehr: hält mehr Stöße aus.",
                        "This many times their own weight. Lower: fewer bars. Higher: they bear more knocks.",
                    )),
                ));
            }
        }
        rows.push(row(tr("Spiel", "Play"), self.number("clearance")));
        rows.push(row(
            "",
            small(tr("Zugabe an jedem Loch, in das etwas kommt.", "Added to every hole something goes into.")),
        ));
        rows.push(row(
            tr("Testdruck", "Test print"),
            Node::Button {
                id: "test".into(),
                label: tr("Testplatte erzeugen", "Make a test plate").into(),
                primary: false,
                enabled: self.busy.is_none(),
            },
        ));
        rows.push(row(
            "",
            small(tr(
                "Zuerst drucken: Sie zeigt, welches Spiel passt und welche Stege halten.",
                "Print it first: it shows which play fits and which bridges hold.",
            )),
        ));
        let place = match s.place {
            Place::Inbox => "inbox",
            Place::Folder => "folder",
            Place::Chosen => "chosen",
        };
        let mut files = Vec::new();
        if spec.magnets {
            files.push(row(
                tr("Umfang", "What"),
                check(
                    "only_shade",
                    tr("Nur ein neuer Schirm, den Sockel habe ich schon", "Only a new shade, I have the base"),
                    s.only_shade,
                ),
            ));
        }
        files.push(row(
            tr("Wohin", "Where to"),
            radio(
                "place",
                &[
                    ("folder", tr("Eigener Ordner", "Its own folder")),
                    ("inbox", tr("Eingang", "Inbox")),
                    ("chosen", tr("Ordner wählen", "Choose a folder")),
                ],
                place,
            ),
        ));
        if s.place == Place::Chosen {
            let label = s.target_label.clone().unwrap_or_else(|| tr("noch keiner", "none yet").into());
            files.push(row(
                tr("Ordner", "Folder"),
                Node::row(vec![Node::label(label), Node::button("folder", tr("Wählen …", "Choose …"))]),
            ));
        }
        files.push(row(
            tr("Druckliste", "Print list"),
            check("print_list", tr("Teile auf eine Druckliste setzen", "Put the parts on a print list"), !s.no_list),
        ));
        let mut out = vec![form("printing", rows), strong(tr("Dateien", "Files")), form("files", files)];
        if facts.is_some() {
            out.push(small(tr(
                "Dazu kommen eine Bauanleitung (englisch) und die Projektdatei, die auch die Shadowgrove-App öffnet.",
                "Assembly steps come along, and the project file, which the Shadowgrove app opens too.",
            )));
        }
        out
    }

    /// The field for a number of the lamp, within its range.
    fn number(&self, id: &str) -> Node {
        let n = number(id).expect("a number of the lamp");
        let s = &self.state.spec;
        let (lo, hi) = (n.range)(s);
        Node::NumberInput {
            id: id.into(),
            value: (n.get)(s).clamp(lo, hi),
            min: Some(lo),
            max: Some(hi),
            step: Some(n.step),
            unit: n.unit,
            decimals: Some(if n.step < 0.1 { 2 } else { u8::from(n.step < 1.0) }),
            enabled: true,
        }
    }
}

/// A number of the lamp in the unit the user sees.
struct Number {
    get: fn(&Spec) -> f64,
    set: fn(&mut Spec, f64),
    range: fn(&Spec) -> (f64, f64),
    unit: Unit,
    step: f64,
}

/// Sockets that are easy to buy: id, German, English, kind, width and length; for a plate its height and thickness.
const SOCKETS: [(&str, &str, &str, UsbMount, [f64; 3]); 3] = [
    ("board_21", "Platine 21,5 × 12,5", "Board 21.5 × 12.5", UsbMount::Board, [21.5, 12.5, 0.0]),
    ("board_20", "Platine 20 × 14", "Board 20 × 14", UsbMount::Board, [20.0, 14.0, 0.0]),
    ("plate", "Zum Anschrauben 20 × 6,8", "Screw-on 20 × 6.8", UsbMount::Plate, [20.0, 6.8, 1.5]),
];

/// Width and height of the regular shape for each mm of `half`.
fn even(s: &Spec) -> [f64; 2] {
    Spec { half: 1.0, tall: 1.0, ..s.clone() }.size()
}

/// Widths a regular shade can have: the electronics must fit in the base.
fn width_range(s: &Spec) -> (f64, f64) {
    let (k, least) = (even(s)[0], base::least_half(&Spec { tall: 1.0, ..s.clone() }).ceil());
    ((least * k).ceil(), (120.0f64.max(least) * k).ceil())
}

/// The same for the width (0) or the height (1) of a shade that need not be regular.
fn free_range(s: &Spec, k: usize) -> (f64, f64) {
    let [lo, hi] = s.ranges()[k];
    (lo.ceil(), hi.floor().max(lo.ceil()))
}

fn number(id: &str) -> Option<Number> {
    use Unit::{Degrees, Mm, None as Bare, Percent};
    let n = |unit, step, get, set, range| Some(Number { get, set, range, unit, step });
    match id {
        // From the front, as a ruler shows it.
        "width" => n(Mm, 2.0, |s| s.half * even(s)[0], |s, v| (s.half, s.tall) = (v / even(s)[0], 1.0), width_range),
        "free_width" => n(
            Mm,
            2.0,
            |s| s.size()[0],
            |s, v| {
                let high = s.half * s.tall;
                s.half = v / even(s)[0];
                s.tall = high / s.half;
            },
            |s| free_range(s, 0),
        ),
        "free_height" => n(Mm, 2.0, |s| s.size()[1], |s, v| s.tall = v / even(s)[1] / s.half, |s| free_range(s, 1)),
        "cover_depth" => n(Mm, 0.2, |s| s.cover_depth, |s, v| s.cover_depth = v, |_| (0.6, COVER)),
        // The width as measured on the model.
        "outer" => n(
            Mm,
            2.0,
            |s| (s.half + s.thickness) * 2.0,
            |s, v| s.half = v / 2.0 - s.thickness,
            |s| {
                let (lo, hi) = width_range(s);
                (lo + 2.0 * s.thickness, hi + 2.0 * s.thickness)
            },
        ),
        "led_height" => n(
            Mm,
            1.0,
            |s| s.led_height,
            |s, v| s.led_height = v,
            |s| {
                if s.mode == Mode::Ceiling { (45.0, (s.disc_height - 25.0).max(50.0)) } else { (60.0, 220.0) }
            },
        ),
        "disc_height" => n(Mm, 1.0, |s| s.disc_height, |s, v| s.disc_height = v, |_| (80.0, 220.0)),
        "ceiling" => n(Mm, 50.0, |s| s.ceiling, |s, v| s.ceiling = v, |_| (600.0, 4000.0)),
        "viewer" => n(Mm, 100.0, |s| s.viewer, |s, v| s.viewer = v, |_| (500.0, 6000.0)),
        "hidden" => n(Percent, 5.0, |s| s.hidden * 100.0, |s, v| s.hidden = v / 100.0, |_| (0.0, 100.0)),
        "reach" => n(Percent, 1.0, |s| s.reach * 100.0, |s, v| s.reach = v / 100.0, |_| (60.0, 95.0)),
        "thickness" => n(Mm, 0.1, |s| s.thickness, |s, v| s.thickness = v, |_| (0.8, 4.0)),
        // The head keeps what it stands over.
        "switch_hole" => n(
            Mm,
            0.1,
            |s| s.switch_hole,
            |s, v| (s.switch_head, s.switch_hole) = (s.switch_head + v - s.switch_hole, v),
            |_| (4.0, 22.0),
        ),
        "slot_width" => n(Mm, 0.1, |s| s.slot_width, |s, v| s.slot_width = v, |_| (4.0, 30.0)),
        "slot_height" => n(Mm, 0.1, |s| s.slot_height, |s, v| s.slot_height = v, |_| (3.0, 22.0)),
        "slot_rim" => n(Mm, 0.1, |s| s.slot_rim, |s, v| s.slot_rim = v, |_| (0.3, 4.0)),
        "usb_width" => n(
            Mm,
            0.1,
            |s| s.usb_width,
            |s, v| s.usb_width = v,
            |s| (if s.usb_mount == UsbMount::Plate { 16.0 } else { 12.0 }, 30.0),
        ),
        "usb_length" => n(Mm, 0.1, |s| s.usb_length, |s, v| s.usb_length = v, |_| (8.0, 25.0)),
        "usb_height" => n(Mm, 0.1, |s| s.usb_height, |s, v| s.usb_height = v, |_| (4.0, 14.0)),
        "usb_thickness" => n(Mm, 0.1, |s| s.usb_thickness, |s, v| s.usb_thickness = v, |_| (0.8, 3.0)),
        "switch_head" => {
            n(Mm, 0.1, |s| s.switch_head, |s, v| s.switch_head = v, |s| (s.switch_hole + 0.5, s.switch_hole + 8.0))
        }
        "magnet_d" => n(Mm, 0.1, |s| s.magnet_d, |s, v| s.magnet_d = v, |_| (3.0, 10.0)),
        "magnet_h" => n(Mm, 0.1, |s| s.magnet_h, |s, v| s.magnet_h = v, |_| (1.0, 2.4)),
        "tab_height" => n(Mm, 1.0, |s| s.tab_height, |s, v| s.tab_height = v, |_| (2.0, 20.0)),
        "tab_width" => n(Mm, 1.0, |s| s.tab_width, |s, v| s.tab_width = v, |s| (4.0, s.tab_room().floor())),
        // Up to the frame's own thickness.
        "tab_thickness" => n(Mm, 0.1, |s| s.tab_thickness, |s, v| s.tab_thickness = v, |_| (0.8, 3.4)),
        "tube_outer" => n(Mm, 0.5, |s| s.tube_outer, |s, v| s.tube_outer = v, |s| (s.bore() + 1.0, 30.0)),
        "tube_inner" => n(
            Mm,
            0.5,
            |s| s.tube_inner,
            |s, v| s.tube_inner = v,
            |s| (s.bore(), (s.tube_outer - 1.0).max(s.bore() + 0.5)),
        ),
        "tube_length" => n(
            Mm,
            1.0,
            |s| s.tube_length,
            |s, v| s.tube_length = v,
            |s| {
                let [least, most] = base::tube_range(s);
                (least, most.max(least + 1.0))
            },
        ),
        "led_spot" => n(Mm, 0.1, |s| s.led_spot, |s, v| s.led_spot = v, |_| (0.2, 4.0)),
        "led_d" => n(Mm, 0.1, |s| s.led_d, |s, v| s.led_d = v, |_| (3.0, 10.0)),
        "size" => n(
            Mm,
            10.0,
            |s| s.placement.width,
            |s, v| s.placement.width = v,
            |s| (50.0, if s.mode == Mode::Ceiling { 8000.0 } else { 3000.0 }),
        ),
        "x" => n(Mm, 5.0, |s| s.placement.x, |s, v| s.placement.x = v, |_| (-5000.0, 5000.0)),
        "y" => n(Mm, 5.0, |s| s.placement.y, |s, v| s.placement.y = v, |_| (-5000.0, 5000.0)),
        "rotation" => n(Degrees, 1.0, |s| s.placement.rotation, |s, v| s.placement.rotation = v, |_| (-180.0, 180.0)),
        "ring_height" => n(
            Mm,
            10.0,
            |s| s.placement.ring_height,
            |s, v| s.placement.ring_height = v,
            |s| (30.0, if s.mode == Mode::Ceiling { 3000.0 } else { 800.0 }),
        ),
        "ring_repeat" => n(
            Bare,
            1.0,
            |s| f64::from(s.placement.ring_repeat),
            |s, v| s.placement.ring_repeat = v.round() as u32,
            |_| (1.0, 12.0),
        ),
        "threshold" => n(
            Percent,
            1.0,
            |s| s.placement.threshold * 100.0,
            |s, v| s.placement.threshold = v / 100.0,
            |_| (2.0, 98.0),
        ),
        "smooth" => n(Bare, 1.0, |s| s.placement.smooth, |s, v| s.placement.smooth = v.round(), |_| (0.0, 30.0)),
        "min_width" => n(Mm, 0.1, |s| s.min_width, |s, v| s.min_width = v, |_| (0.4, 3.0)),
        "bridge_width" => n(Mm, 0.1, |s| s.bridge_width, |s, v| s.bridge_width = v, |_| (0.4, 6.0)),
        "load" => n(Bare, 1.0, |s| s.load, |s, v| s.load = v.round(), |_| (1.0, 60.0)),
        "clearance" => n(Mm, 0.05, |s| s.clearance, |s, v| s.clearance = v, |_| (0.0, 0.6)),
        _ => None,
    }
}

fn full() -> &'static str {
    tr("Mehr Bilder passen nicht auf eine Lampe.", "That is as many pictures as one lamp can take.")
}

fn pick_folder() -> Effect {
    let title = tr("Wohin mit der Lampe?", "Where should the lamp go?").into();
    Effect::PickFolder { id: "place".into(), title: Some(title) }
}

fn choices<'a>(of: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<Choice> {
    of.into_iter().map(|(value, label)| Choice { value: value.into(), label: label.into() }).collect()
}

fn radio(id: &str, options: &[(&str, &str)], selected: &str) -> Node {
    Node::Radio { id: id.into(), options: choices(options.iter().copied()), selected: selected.into() }
}

fn check(id: &str, label: &str, checked: bool) -> Node {
    Node::Checkbox { id: id.into(), label: label.into(), checked, enabled: true }
}

fn row(label: &str, node: Node) -> FormRow {
    FormRow { label: label.into(), node }
}

fn form(id: &str, rows: Vec<FormRow>) -> Node {
    Node::Form { id: id.into(), rows, submit: None }
}

fn strong(text: &str) -> Node {
    Node::Label { text: text.into(), style: TextStyle::Strong }
}

fn small(text: impl Into<String>) -> Node {
    Node::Label { text: text.into(), style: TextStyle::Small }
}

fn base64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The tiles, drawn by the test `draw_the_tiles`.
fn tile_of(what: &str) -> &'static [u8] {
    match what {
        "tree" => include_bytes!("../assets/tiles/tree.png"),
        "mandala" => include_bytes!("../assets/tiles/mandala.png"),
        "stars" => include_bytes!("../assets/tiles/stars.png"),
        "cells" => include_bytes!("../assets/tiles/cells.png"),
        "leaves" => include_bytes!("../assets/tiles/leaves.png"),
        "skyline" => include_bytes!("../assets/tiles/skyline.png"),
        "forest" => include_bytes!("../assets/tiles/forest.png"),
        "mountains" => include_bytes!("../assets/tiles/mountains.png"),
        _ => include_bytes!("../assets/tiles/own.png"),
    }
}
