//! The tools for the AI: what there is, how a lamp will look, making its files, the test print.
//! Files are made by tool jobs (no deadline) and always wait in the review.

use meshgrove_plugin_api::{Bundle, BundleJob, ToolDef};
use serde::Deserialize;
use serde_json::{Value, json};
use shadowgrove_core::Spec;
use shadowgrove_core::patterns::Pattern;
use shadowgrove_core::spec::{Layout, Mode};

use crate::host::Ctx;
use crate::jobs::{Make, Test, report};
use crate::lang;
use crate::project::{KINDS, Project, Source, kind_id, start};
use crate::{preview, wall};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ToolError {
    Invalid(String),
    Failed(String),
}

/// A tool's answer: for the AI to read, files for the library, a PNG for it to look at.
pub(crate) type Answer = (Value, Option<Bundle>, Option<Vec<u8>>);

fn lamp_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {"type": "string", "description": "project, file and folder name"},
            "svg": {"type": "string", "description": "the picture as SVG text: dark shapes become shadow, white and empty stay light. No <text>, use paths. Bold connected silhouettes work best"},
            "pattern": {"type": "object", "description": "instead of svg: a built-in picture", "properties": {
                "kind": {"type": "string", "enum": KINDS.map(kind_id)},
                "seed": {"type": "integer", "minimum": 0},
                "detail": {"type": "number", "minimum": 0, "maximum": 1}
            }, "required": ["kind"]},
            "spec": {"type": "object", "description": "settings that differ from options.spec, lengths in mm"},
            "project": {"type": "object", "description": "a whole *.shadowgrove.json instead of the fields above"},
            "printer": {"type": "string", "description": "one of options.printers; the main one when left out"},
            "only_shade": {"type": "boolean", "description": "leave out the base: a further shade for one already printed"}
        }
    })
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
            "Makes a small test plate that shows which play fits the push button, magnets and LED on the user's \
             printer, and which bridges print cleanly. Worth printing before the first lamp.",
            json!({"type": "object", "properties": {"switch_hole": {"type": "number", "description": "hole for the push button in mm, default 12"}}}),
            true,
        ),
    ]
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Args {
    name: String,
    svg: Option<String>,
    pattern: Option<Value>,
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
            return Ok(Project::new(&p.name, &p.spec, &p.source));
        }
        let source = match (&self.svg, &self.pattern) {
            (Some(svg), _) => Source::data_url("picture.svg", svg.as_bytes()),
            (None, Some(p)) => {
                let mut full = json!({"seed": 1, "detail": 0.4});
                if let (Some(full), Some(p)) = (full.as_object_mut(), p.as_object()) {
                    full.extend(p.clone());
                }
                Source::Pattern(serde_json::from_value::<Pattern>(full).map_err(|e| format!("pattern: {e}"))?)
            }
            _ => return Err("give svg, pattern or project".into()),
        };
        let mode = match self.spec["mode"].as_str() {
            Some("corner") => Mode::Corner,
            Some("ceiling") => Mode::Ceiling,
            _ => Mode::Wall,
        };
        let mut spec = Spec { bed, ..Spec::default() };
        start(&mut spec, mode);
        if source.ring() {
            spec.placement.layout = Layout::Ring;
        }
        let mut full = json!(spec);
        if !self.spec.is_null() {
            merge(&mut full, &self.spec, "spec")?;
        }
        let spec = serde_json::from_value::<Spec>(full).map_err(|e| format!("spec: {e}"))?;
        Ok(Project::new(&self.name, &spec, &source))
    }
}

fn options(ctx: &Ctx) -> Value {
    let printers: Vec<Value> =
        ctx.info.printers.iter().map(|p| json!({"name": p.name, "bed_mm": ctx.printer(Some(&p.name)).1})).collect();
    json!({
        "spec": Spec::default(),
        "spec_help": {
            "mode": "wall | corner (a diamond folded into a corner of the room, its picture over both walls) | ceiling (a table lamp that throws it up)",
            "sides": "0: round, 3 to 8: flat sides; one_piece: print them as one, with supports. A corner lamp always has 4 sides to glue",
            "half": "from the lamp's axis to the shade's inside; led_height: from the wall to the LED",
            "reach": "how tall the shade may get, as a share of led_height",
            "disc_height, ceiling": "ceiling lamps only",
            "viewer": "corner lamps only: from the corner to the eye of whoever looks straight into it; the picture is bent to look right from there",
            "placement": "where the picture lies on the wall in mm, x right and y up from the lamp's middle. layout flat uses x, y, width, rotation; ring wraps a strip round the lamp and uses ring_height, ring_repeat, rotation. invert swaps light and dark, surround makes everything outside the picture shadow, threshold 0..1 sets what counts as dark, smooth rounds outlines",
            "hidden": "0..1: folds the shade so the picture cannot be seen in it, the shadow stays the same (not in a corner)",
            "blackout": "the shade goes on up past the LED, so light only leaves through the picture (not on ceilings)",
            "cover_picture": "none | inlay | glued: the part of a flat picture that the lamp covers, on its cover: in two colours, or as pieces to glue into pockets (not on ceilings)",
            "frame_tabs": "tabs on the magnet frame that make glueing easier; tab_height, tab_width, tab_thickness: their size",
            "clear_tube": "a bought clear tube holds the LED instead of two printed arms, which throw stripes; tube_outer, tube_inner, tube_length: its size (not on ceilings)",
            "led_kind": "hat (5 mm LED with two legs) | star (1 W LED on a 20 mm star board with its own resistor: brighter; set led_spot to 1; a clear tube needs 23 mm inside)",
            "led_spot": "diameter of the glowing spot, only for the preview",
            "bridges": "ties loose bits; braces: extra bars for pieces that hold less than load times their own weight (load 1 to 60); min_width: narrower material is thickened",
            "power": "battery (2 x AA) | usb_c",
            "switch_hole, switch_head": "latching push button: 12/14, 16/18, 19/22 or 22/25 mm",
            "magnets": "shades can be swapped",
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
            project.source.load().map_err(ToolError::Invalid)?;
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
