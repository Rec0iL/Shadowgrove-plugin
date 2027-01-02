//! The tools for the AI: what there is, how a lamp will look, making its files, the test print.
//! Files are made by tool jobs (no deadline) and always wait in the review.

use meshgrove_plugin_api::{Bundle, BundleJob, ToolDef};
use serde::Deserialize;
use serde_json::{Value, json};
use shadowgrove_core::Spec;
use shadowgrove_core::patterns::Pattern;
use shadowgrove_core::spec::{Mode, Placement};

use crate::host::Ctx;
use crate::jobs::{Make, Test, report};
use crate::lang;
use crate::layers::{self, Joins, Layer, Pile, Spot};
use crate::project::{Font, KINDS, MOST_LETTERS, Project, Source, kind_id, lay, start};
use crate::{preview, wall};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ToolError {
    Invalid(String),
    Failed(String),
}

/// A tool's answer: for the AI to read, files for the library, a PNG for it to look at.
pub(crate) type Answer = (Value, Option<Bundle>, Option<Vec<u8>>);

fn lamp_schema() -> Value {
    // What makes one picture.
    let picture = json!({
        "svg": {"type": "string", "description": "the picture as SVG text: dark shapes become shadow, white and empty stay light. No <text> in it, use the field text. Bold connected silhouettes work best"},
        "as_drawn": {"type": "boolean", "description": "keep small flaws of an svg that repeats round its middle, like a star; otherwise they are evened out, so the bridges come out even too"},
        "pattern": {"type": "object", "description": "instead of svg: a built-in picture", "properties": {
            "kind": {"type": "string", "enum": KINDS.map(kind_id)},
            "seed": {"type": "integer", "minimum": 0},
            "detail": {"type": "number", "minimum": 0, "maximum": 1}
        }, "required": ["kind"]},
        "text": {"type": "string", "maxLength": MOST_LETTERS, "description": "instead of svg: a name or a text, \\n for a new line"},
        "font": {"type": "string", "enum": Font::ALL.map(|f| f.1), "description": "for text"}
    });
    let mut one = picture.clone();
    one["placement"] = json!({"type": "object", "description": "where it lies, as spec.placement; what is left out gets a fitting value. surround only counts in the first one, for all"});
    one["joins"] = json!({"type": "string", "enum": Joins::ALL.map(|j| j.1), "description": "what it does with those before it. adds: dark where either is dark; lights: light where either is light; cuts: its dark parts become light; either: dark where only one is dark; covers: inside its frame only it counts"});
    let mut all = json!({
        "name": {"type": "string", "description": "project, file and folder name"},
        "pictures": {"type": "array", "maxItems": layers::MOST, "description": "instead of a single picture: several that become one shadow, the one furthest back first", "items": {"type": "object", "properties": one}},
        "spec": {"type": "object", "description": "settings that differ from options.spec, lengths in mm"},
        "project": {"type": "object", "description": "a whole *.shadowgrove.json instead of the fields above"},
        "printer": {"type": "string", "description": "one of options.printers; the main one when left out"},
        "only_shade": {"type": "boolean", "description": "leave out the base: a further shade for one already printed"}
    });
    if let (Some(all), Value::Object(picture)) = (all.as_object_mut(), picture) {
        all.extend(picture);
    }
    json!({"type": "object", "properties": all})
}

pub(crate) fn defs() -> Vec<ToolDef> {
    let tool = |name: &str, description: &str, input_schema: Value, bundles: bool| ToolDef {
        name: name.into(),
        description: description.into(),
        input_schema,
        bundles,
    };
    vec![
        tool(
            "options",
            "What Shadowgrove makes: lamps to print whose shade throws a picture as a shadow on a wall, in a \
             corner or on the ceiling. Every setting with its default, the built-in pictures and the user's \
             printers. Call it first.",
            json!({"type": "object", "properties": {}}),
            false,
        ),
        tool(
            "preview",
            "Shows how a lamp will look: a picture of its shadow on the wall, the parts, and what is wrong (loose \
             bits, parts of the picture out of reach or behind the base). Makes no files.",
            lamp_schema(),
            false,
        ),
        tool(
            "generate",
            "Makes the lamp's files (an STL per part, a print list, assembly steps, the project file) in the \
             background; they wait in the user's review. Look at preview first.",
            lamp_schema(),
            true,
        ),
        tool(
            "test_print",
            "Makes a small test plate that shows which play fits the switch, magnets and LED on the user's \
             printer, and which bridges print cleanly. Worth printing before the first lamp.",
            json!({"type": "object", "properties": {"switch_hole": {"type": "number", "description": "hole for a round switch in mm, default 12"}}}),
            true,
        ),
    ]
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Pic {
    svg: Option<String>,
    pattern: Option<Value>,
    text: Option<String>,
    font: Font,
    as_drawn: bool,
    placement: Value,
    joins: Joins,
}

impl Pic {
    fn source(&self) -> Result<Source, String> {
        let source = match (&self.svg, &self.pattern, &self.text) {
            (Some(svg), ..) => Source::data_url("picture.svg", svg.as_bytes(), self.as_drawn),
            (None, Some(p), _) => {
                let mut full = json!({"seed": 1, "detail": 0.4});
                if let (Some(full), Some(p)) = (full.as_object_mut(), p.as_object()) {
                    full.extend(p.clone());
                }
                Source::Pattern(serde_json::from_value::<Pattern>(full).map_err(|e| format!("pattern: {e}"))?)
            }
            (None, None, Some(text)) => Source::text(text, self.font),
            _ => return Err("give svg, pattern, text, pictures or project".into()),
        };
        if source.sound() { Ok(source) } else { Err(format!("text must have 1 to {MOST_LETTERS} letters")) }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Args {
    name: String,
    #[serde(flatten)]
    pic: Pic,
    pictures: Vec<Pic>,
    spec: Value,
    project: Option<Value>,
    printer: Option<String>,
    only_shade: bool,
}

/// Lays `over` on `base`; a name the lamp does not have is a mistake worth telling.
fn merge(base: &mut Value, over: &Value, at: &str) -> Result<(), String> {
    let (Some(base), Some(over)) = (base.as_object_mut(), over.as_object()) else {
        return Err(format!("{at} must be an object"));
    };
    for (k, v) in over {
        let slot = base.get_mut(k).ok_or_else(|| format!("{at} has no setting {k:?}; options lists them"))?;
        if slot.is_object() { merge(slot, v, &format!("{at}.{k}"))? } else { *slot = v.clone() }
    }
    Ok(())
}

impl Args {
    fn project(&self, ctx: &Ctx) -> Result<Project, String> {
        let (_, bed) = ctx.printer(self.printer.as_deref());
        if let Some(p) = &self.project {
            let mut p = Project::parse(&p.to_string())?;
            p.spec.bed = bed;
            return Ok(Project::new(&p.name, &p.spec, &p.source).with(&p.pile));
        }
        let first = self.pictures.first().unwrap_or(&self.pic);
        let source = first.source()?;
        if !self.pictures.is_empty() && !self.spec["placement"].is_null() {
            return Err("with pictures each one has its own placement; leave out spec.placement".into());
        }
        if self.pictures.len() > layers::MOST {
            return Err(format!("one lamp takes at most {} pictures", layers::MOST));
        }
        let mode = match self.spec["mode"].as_str() {
            Some("corner") => Mode::Corner,
            Some("ceiling") => Mode::Ceiling,
            _ => Mode::Wall,
        };
        let mut spec = Spec { bed, ..Spec::default() };
        start(&mut spec, mode);
        lay(&mut spec, &source);
        let mut full = json!(spec);
        if !self.spec.is_null() {
            merge(&mut full, &self.spec, "spec")?;
        }
        if !first.placement.is_null() {
            merge(&mut full["placement"], &first.placement, "placement")?;
        }
        let spec = serde_json::from_value::<Spec>(full).map_err(|e| format!("spec: {e}"))?;
        let p = Project::new(&self.name, &spec, &source);
        let mut all = p.all();
        for pic in self.pictures.iter().skip(1) {
            let source = pic.source()?;
            let mut on = json!(layers::free_spot(&p.spec, &all, source.load()?.tall()));
            if !pic.placement.is_null() {
                merge(&mut on, &pic.placement, "placement")?;
            }
            let on = serde_json::from_value::<Placement>(on).map_err(|e| format!("placement: {e}"))?;
            all.push(Layer { source, placement: Spot { on, joins: pic.joins } });
        }
        Ok(p.with(&Pile::split(all, 0).1))
    }
}

fn options(ctx: &Ctx) -> Value {
    let printers: Vec<Value> =
        ctx.info.printers.iter().map(|p| json!({"name": p.name, "bed_mm": ctx.printer(Some(&p.name)).1})).collect();
    json!({
        "spec": Spec::default(),
        "spec_help": {
            "mode": "wall | corner (folded into a corner of the room, its picture over both walls) | ceiling (a table lamp that throws it up)",
            "sides": "0: round, 3 to 8: flat sides. pointed: with 4 sides, a diamond; corner lamps start as one. one_piece: print the sides as one, with supports (not in a corner). side_numbers: a small number inside each side",
            "tall": "height for its width, 0.5 to 2: 1 is regular, others make an oval or a rectangle",
            "half": "from the lamp's axis to the shade's inside; led_height: from the wall to the LED",
            "reach": "how tall the shade may get, as a share of led_height",
            "disc_height, ceiling": "ceiling lamps only",
            "viewer": "corner lamps only: from the corner to the eye of whoever looks straight into it; the picture is bent to look right from there",
            "placement": "where the picture lies on the wall in mm, x right and y up from the lamp's middle. layout flat uses x, y, width, rotation; ring wraps a strip round the lamp and uses ring_height, ring_repeat, rotation. invert swaps light and dark, surround makes everything outside the picture shadow, threshold 0..1 sets what counts as dark, smooth rounds outlines",
            "hidden": "0..1: folds the shade so the picture cannot be seen in it, the shadow stays the same (not in a corner)",
            "blackout": "the shade goes on up past the LED, so light only leaves through the picture (not on ceilings)",
            "cover_picture": "none | inlay | glued: the part of a flat picture that the lamp covers, on its cover: in two colours, or as pieces to glue into pockets (not on ceilings). With inlay, cover_depth: how deep, 0.6 to 3.2 (right through), cap_picture: on the cap in the middle too",
            "frame_tabs": "tabs on the magnet frame that make glueing easier; tab_height, tab_width, tab_thickness: their size",
            "clear_tube": "a bought clear tube holds the LED instead of two printed arms, which throw stripes; tube_outer, tube_inner, tube_length: its size (not on ceilings)",
            "led_kind": "hat (5 mm LED with two legs) | star (1 W LED on a 20 mm star board with its own resistor: brighter; set led_spot to 1; a clear tube needs 23 mm inside)",
            "led_spot": "diameter of the glowing spot, only for the preview",
            "bridges": "ties loose bits; bridge_width: the widest one, up to 6, each is only as wide as it has to be; braces: extra bars for pieces that hold less than load times their own weight (load 1 to 60); min_width: narrower material is thickened",
            "power": "battery (2 x AA) | usb_c. A star LED takes three cells, cells: aaa | aa (longer light, wider lamp), and a second resistor",
            "usb_mount": "how the USB-C socket is held: board (glued onto a bench; usb_width 12 to 30 by usb_length 8 to 25) | plate (a screw-on front plate slides into a slot; usb_width 16 to 30, usb_height 4 to 14, usb_thickness 0.8 to 3)",
            "switch_kind": "button (round hole: a latching push button or a small toggle switch) | slot (rectangular hole: a rocker switch that is pushed in)",
            "switch_hole, switch_head": "round switch, 4 to 22 mm: usual are 6/10, 12/14, 16/18, 19/22 or 22/25 mm",
            "slot_width, slot_height, slot_rim": "rectangular switch: what goes into the wall, 4 to 30 by 3 to 22 mm, and how far its edge stands over on each side",
            "magnets": "shades can be swapped; off at first",
            "clearance": "play in every hole, see test_print"
        },
        "good_to_know": "The base covers the middle of the wall: a flat picture should be much larger than the lamp (width 500 to 900 on a wall, about 390 in a corner). Each mode starts with fitting values for led_height and placement; leave them out unless they matter.",
        "patterns": KINDS.map(|k| json!({"kind": kind_id(k), "runs_round_the_lamp": k.ring()})),
        "printers": printers,
    })
}

pub(crate) fn call(name: &str, args: &str, ctx: &Ctx) -> Result<Answer, ToolError> {
    lang::set(&ctx.info);
    let read = |args: &str| serde_json::from_str::<Args>(args).map_err(|e| ToolError::Invalid(e.to_string()));
    let job = |title: &str, kind: &str, params: Value, result: Value| {
        let job = BundleJob { kind: kind.into(), params };
        let bundle = Bundle { title: title.into(), job: Some(job), ..Bundle::default() };
        Ok((result, Some(bundle), None))
    };
    const LATER: &str = "in the background; it waits in the review";
    match name {
        "options" => Ok((options(ctx), None, None)),
        "preview" => {
            let p = read(args)?.project(ctx).map_err(ToolError::Invalid)?;
            let l = preview::lamp(&p, Some(0.3)).map_err(ToolError::Failed)?;
            let png = wall::png(&l.spec, &wall::sheets(&l.spec, &l.facts.reach, &l.parts));
            Ok((json!({"name": p.title(), "parts": l.facts.parts, "report": report(&l.facts)}), None, Some(png)))
        }
        "generate" => {
            let a = read(args)?;
            let project = a.project(ctx).map_err(ToolError::Invalid)?;
            project.all().iter().try_for_each(|l| l.source.load().map(|_| ())).map_err(ToolError::Invalid)?;
            let title = project.title();
            let make = Make { project, only_shade: a.only_shade, print_list: true, inbox: false, target: None };
            job(&title, "generate", json!(make), json!({"name": title, "made": LATER}))
        }
        "test_print" => {
            let v: Value = serde_json::from_str(args).map_err(|e| ToolError::Invalid(e.to_string()))?;
            let hole = v["switch_hole"].as_f64().unwrap_or(12.0);
            let test = Test { spec: Spec { switch_hole: hole, ..Spec::default() }, inbox: false, target: None };
            job(lang::tr("Testdruck", "Test print"), "test", json!(test), json!({"made": LATER}))
        }
        _ => Err(ToolError::Invalid(format!("no tool {name:?}"))),
    }
}
