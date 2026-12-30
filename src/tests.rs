use std::path::PathBuf;

use meshgrove_plugin_api::ui::{BundleOutcome, CanvasChange, Effect, Event, Node, Shape, View};
use meshgrove_plugin_api::{Bundle, HostInfo, PrinterInfo};
use serde_json::{Value, json};
use shadowgrove_core::Spec;
use shadowgrove_core::patterns::{Pattern, make};
use shadowgrove_core::spec::{Layout, LedKind, Mode};

use crate::host::Ctx;
use crate::panel::{Panel, Show, State};
use crate::project::{KINDS, Project, Source, kind_id, lay, start};
use crate::{picture, preview, tools, wall};

/// A black house on nothing, wider than high.
const HOUSE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 200"><path d="M50 180V100L150 40L250 100V180Z"/></svg>"#;

fn ctx(name: &str, language: &str) -> Ctx {
    let root: PathBuf = std::env::temp_dir().join(format!("shadowgrove-plugin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["data/picked", "out"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let info = HostInfo {
        language: language.into(),
        api: "0.4.0".into(),
        printers: vec![
            PrinterInfo { name: "Kobra".into(), bed: [250.0, 250.0, 250.0], nozzle: Some(0.4) },
            PrinterInfo { name: "Tiny".into(), bed: [90.0, 90.0, 90.0], nozzle: Some(0.4) },
        ],
        ..HostInfo::default()
    };
    Ctx { info, data: root.join("data"), out: root.join("out") }
}

fn cleanup(c: &Ctx) {
    let _ = std::fs::remove_dir_all(c.data.parent().unwrap());
}

/// Runs the jobs of `effects` as Meshgrove would; the other effects that come back.
fn run_jobs(panel: &mut Panel, effects: Vec<Effect>) -> Vec<Effect> {
    let (mut out, mut todo) = (Vec::new(), effects);
    while let Some(e) = todo.pop() {
        let Effect::StartJobs { jobs } = e else {
            out.push(e);
            continue;
        };
        for j in jobs {
            let (result, error) = match crate::jobs::run(&j.kind, &j.params.to_string(), &panel.ctx) {
                Ok(r) => (Some(r), None),
                Err(e) => (None, Some(e)),
            };
            todo.extend(panel.event(Event::JobFinished { job: j.id, result, error }));
        }
    }
    out
}

fn send(panel: &mut Panel, event: Event) -> Vec<Effect> {
    let e = panel.event(event);
    run_jobs(panel, e)
}

fn click(panel: &mut Panel, id: &str) -> Vec<Effect> {
    send(panel, Event::Click { id: id.into() })
}

fn change(panel: &mut Panel, id: &str, value: Value) -> Vec<Effect> {
    send(panel, Event::Changed { id: id.into(), value })
}

/// A panel with its preview worked out.
fn opened(c: &Ctx, state: Option<&str>) -> Panel {
    let mut panel = Panel::new(state, c.clone());
    send(&mut panel, Event::HostChanged { info: c.info.clone() });
    panel
}

fn pick(panel: &mut Panel, name: &str, bytes: &[u8]) -> Vec<Effect> {
    let path = panel.ctx.data.join("picked").join(name);
    std::fs::write(&path, bytes).unwrap();
    let path = path.to_string_lossy().into_owned();
    send(panel, Event::FilePicked { id: "picture".into(), name: name.into(), path })
}

fn bundle_of(effects: &[Effect]) -> Bundle {
    let found = effects.iter().find_map(|e| match e {
        Effect::ApplyBundle { bundle } => Some(bundle.clone()),
        _ => None,
    });
    found.unwrap_or_else(|| panic!("no bundle in {effects:?}"))
}

fn files(c: &Ctx) -> Vec<String> {
    let mut names: Vec<_> =
        std::fs::read_dir(&c.out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn texts(view: &View) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => {
                for (k, v) in o {
                    match v {
                        Value::String(s)
                            if ["text", "label", "caption", "title", "alt", "hint"].contains(&k.as_str()) =>
                        {
                            out.push(s.clone())
                        }
                        _ => walk(v, out),
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(&serde_json::to_value(view).unwrap(), &mut out);
    out
}

/// Every number in its field's range, every mesh there, and the view reads back.
fn whole(panel: &Panel, after: &str) {
    let view = panel.view();
    let back: View = serde_json::from_value(serde_json::to_value(&view).unwrap()).unwrap();
    assert_eq!(back, view, "{after}");
    let mut primary = 0;
    for n in view.root.walk() {
        match n {
            Node::NumberInput { id, value, min: Some(lo), max: Some(hi), .. } => {
                assert!(lo < hi && (lo - 1e-9..=hi + 1e-9).contains(value), "{after}: {id} = {value} in {lo}..{hi}");
            }
            Node::MeshPicture { key, .. } => assert!(panel.mesh(key).is_some(), "{after}: no mesh {key}"),
            Node::MeshView { key, overlay, .. } => {
                let mesh = panel.mesh(key);
                assert_eq!(mesh.is_some(), panel.preview.is_some(), "{after}");
                if let (Some(m), Some(o)) = (mesh, overlay) {
                    let classes = panel.mesh(&o.key).unwrap().indices;
                    assert_eq!(classes.len() * 3, m.indices.len(), "{after}: a colour per triangle");
                    assert!(classes.iter().all(|&c| (c as usize) < o.palette.len()), "{after}");
                }
            }
            Node::Button { primary: true, .. } => primary += 1,
            Node::Unknown => panic!("{after}: a node Meshgrove does not know"),
            _ => {}
        }
    }
    assert_eq!(primary, 4, "{after}: one main button in each step");
}

#[test]
fn the_manifest_and_the_tools_are_what_meshgrove_takes() {
    crate::manifest().check().unwrap();
    let defs = tools::defs();
    assert!(defs.len() <= meshgrove_plugin_api::manifest::MAX_TOOLS);
    for d in &defs {
        assert!(meshgrove_plugin_api::manifest::valid_tool_name(&d.name));
        assert!(d.input_schema.to_string().len() < meshgrove_plugin_api::manifest::MAX_SCHEMA_BYTES);
    }
}

#[test]
fn the_panel_makes_a_lamp_into_the_library() {
    let c = ctx("make", "en");
    let mut panel = opened(&c, None);
    assert!(panel.preview.is_some());
    change(&mut panel, "name", json!("Our tree: 1/2"));
    let bundle = bundle_of(&click(&mut panel, "make"));
    assert_eq!(bundle.folder.as_deref(), Some("Shadowgrove/Our tree- 1-2"));
    let names = files(&c);
    let items = &bundle.lists[0].items;
    assert_eq!(names.iter().filter(|n| n.ends_with(".stl")).count(), items.len());
    assert!(items.iter().all(|i| names.contains(&i.path)), "{items:?} in {names:?}");
    assert!(names.iter().any(|n| n == "Our tree- 1-2 - Side 4.stl"), "{names:?}");
    // The project file opens again as it was.
    let text = std::fs::read_to_string(c.out.join("Our tree- 1-2.shadowgrove.json")).unwrap();
    assert_eq!(Project::parse(&text).unwrap(), panel.project());
    // Only the shade: the base's parts stay out, and nothing of the last bundle is left.
    change(&mut panel, "only_shade", json!(true));
    change(&mut panel, "print_list", json!(false));
    let bundle = bundle_of(&click(&mut panel, "make"));
    assert!(bundle.lists.is_empty());
    let stl: Vec<_> = files(&c).into_iter().filter(|n| n.ends_with(".stl")).collect();
    assert_eq!(stl.len(), 5, "four sides and the magnet frame: {stl:?}");
    cleanup(&c);
}

#[test]
fn a_picture_on_the_cover_goes_with_the_shade() {
    let c = ctx("cover", "en");
    let mut panel = opened(&c, None);
    for (id, value) in [("blackout", json!(true)), ("frame_tabs", json!(true)), ("cover_picture", json!("glued"))] {
        change(&mut panel, id, value);
    }
    change(&mut panel, "only_shade", json!(true));
    let s = &panel.state.spec;
    assert!(s.blacked_out() && s.frame_tabs && s.pictured_cover());
    bundle_of(&click(&mut panel, "make"));
    let stl: Vec<_> = files(&c).into_iter().filter(|n| n.ends_with(".stl")).collect();
    // Four sides, the frame, and the cover with its pieces: another picture needs another cover.
    assert_eq!(stl.len(), 7, "{stl:?}");
    assert!(stl.iter().any(|n| n.ends_with("Cover picture.stl")), "{stl:?}");
    cleanup(&c);
}

#[test]
fn a_corner_lamp_takes_the_tube_and_every_tab() {
    let c = ctx("corner", "de");
    let mut panel = opened(&c, None);
    change(&mut panel, "mode", json!("corner"));
    for id in ["clear_tube", "frame_tabs"] {
        change(&mut panel, id, json!(true));
    }
    for (id, value) in [("viewer", 3000), ("tab_height", 8), ("tab_width", 40), ("tab_thickness", 2)] {
        change(&mut panel, id, json!(value));
    }
    let s = &panel.state.spec;
    assert!(s.cornered() && s.tubed() && s.frame_tabs);
    assert_eq!([s.viewer, s.tab_height, s.tab_width, s.tab_thickness], [3000.0, 8.0, 40.0, 2.0]);
    change(&mut panel, "step", json!(1));
    whole(&panel, "corner");
    let fields = serde_json::to_string(&panel.view()).unwrap();
    assert!(!fields.contains("\"sides\"") && !fields.contains("\"hidden\""), "a corner lamp is always a diamond");
    bundle_of(&click(&mut panel, "make"));
    let stl: Vec<_> = files(&c).into_iter().filter(|n| n.ends_with(".stl")).collect();
    for part in ["Sockel links", "Deckel rechts", "Magnetrahmen links", "Rohrfuß", "LED-Stopfen", "Seite 4"] {
        assert!(stl.iter().any(|n| n.ends_with(&format!(" - {part}.stl"))), "{part} in {stl:?}");
    }
    cleanup(&c);
}

#[test]
fn a_star_led_widens_the_tube_and_gets_its_holder() {
    let c = ctx("star", "en");
    let mut panel = opened(&c, None);
    change(&mut panel, "clear_tube", json!(true));
    change(&mut panel, "led_kind", json!("star"));
    let s = &panel.state.spec;
    assert_eq!((s.led_kind, s.led_spot, s.tube_outer, s.tube_inner), (LedKind::Star, 1.0, 30.0, 26.0));
    bundle_of(&click(&mut panel, "make"));
    assert!(files(&c).iter().any(|n| n.ends_with("LED plug.stl")));
    change(&mut panel, "led_kind", json!("hat"));
    assert_eq!((panel.state.spec.led_kind, panel.state.spec.led_spot), (LedKind::Hat, 1.6));
    cleanup(&c);
}

#[test]
fn heavy_pieces_get_bars_where_the_user_asks_for_them() {
    let c = ctx("bars", "en");
    // Seven branches on wide stems round a tall lamp: each holds about 18 times its weight.
    let project = json!({
        "app": "shadowgrove",
        "spec": {"sides": 0, "half": 99, "led_height": 210, "reach": 0.95, "placement": {"width": 1200}},
        "source": {"type": "pattern", "kind": "leaves", "seed": 1, "detail": 0.4}
    });
    let state = State::of(&serde_json::from_value(project).unwrap());
    let mut panel = opened(&c, Some(&serde_json::to_string(&state).unwrap()));
    let bars = |p: &Panel| texts(&p.view()).iter().any(|t| t.contains("share the weight"));
    let asks = |p: &Panel| serde_json::to_string(&p.view()).unwrap().contains("\"load\"");
    change(&mut panel, "step", json!(3));
    assert!(asks(&panel) && !bars(&panel));
    change(&mut panel, "load", json!(40));
    assert!(bars(&panel), "{:?}", texts(&panel.view()));
    whole(&panel, "bars");
    change(&mut panel, "braces", json!(false));
    assert!(!asks(&panel) && !bars(&panel));
    cleanup(&c);
}

#[test]
fn a_folder_is_asked_for_once_and_named_in_the_bundle() {
    let c = ctx("folder", "de");
    let mut panel = opened(&c, None);
    change(&mut panel, "place", json!("chosen"));
    let asked = click(&mut panel, "make");
    assert!(matches!(asked[..], [Effect::PickFolder { .. }]), "{asked:?}");
    let e = send(
        &mut panel,
        Event::FolderPicked { id: "place".into(), target: "token".into(), label: "Werkstatt/Lampen".into() },
    );
    let b = bundle_of(&e);
    assert_eq!((b.target.as_deref(), b.folder.as_deref()), (Some("token"), Some("Lampe Baum")));
    let test = bundle_of(&click(&mut panel, "test"));
    assert_eq!((test.target.as_deref(), test.folder.as_deref()), (Some("token"), Some("Testdruck")));
    assert_eq!(files(&c), ["Testdruck - Testplatte.stl", "Testdruck.md"]);
    change(&mut panel, "place", json!("inbox"));
    let b = bundle_of(&click(&mut panel, "make"));
    assert_eq!((b.target, b.folder), (None, None));
    cleanup(&c);
}

#[test]
fn every_kind_of_lamp_goes_through_every_step() {
    std::thread::scope(|scope| {
        for (mode, language) in [("wall", "de"), ("corner", "en"), ("ceiling", "de")] {
            scope.spawn(move || {
                let c = ctx(&format!("steps-{mode}"), language);
                let mut panel = opened(&c, None);
                change(&mut panel, "mode", json!(mode));
                for kind in ["tree", "forest"] {
                    click(&mut panel, &format!("kind:{kind}"));
                    for sides in ["0", "3", "4"] {
                        change(&mut panel, "sides", json!(sides));
                        change(&mut panel, "step", json!(0));
                        for step in 0..4 {
                            assert_eq!(panel.state.step, step);
                            whole(&panel, &format!("{mode} {kind} {sides} step {step}"));
                            click(&mut panel, "step_next");
                        }
                        let facts = preview::facts(&c.preview_dir(), panel.preview.as_ref().unwrap()).unwrap();
                        assert_eq!(facts.loose, 0, "{mode} {kind} {sides}");
                        assert!(facts.parts.iter().all(|p| p.fits), "{mode} {kind} {sides}: {:?}", facts.parts);
                        for _ in 0..3 {
                            click(&mut panel, "step_back");
                        }
                        assert_eq!(panel.state.step, 0);
                    }
                }
                let bundle = bundle_of(&click(&mut panel, "make"));
                assert!(bundle.lists[0].items.len() >= 7);
                cleanup(&c);
            });
        }
    });
}

/// Mean brightness of the walls inside and outside the picture, up to `far` from the lamp.
fn contrast(spec: &Spec, source: &Source, ground: f64, far: f64) -> (f64, f64) {
    let p = Project::new("", spec, source);
    let l = preview::lamp(&p, Some(0.3)).unwrap();
    let pic = source.load().unwrap().prepared(&p.spec.placement);
    let sheets = wall::sheets(&l.spec, &l.facts.reach, &l.parts);
    let (mut dark, mut lit) = ((0.0, 0u32), (0.0, 0u32));
    for sheet in &sheets {
        for (k, bright) in sheet.bright.iter().enumerate() {
            let [x, y, _] = sheet.point((k % sheet.w) as f64 + 0.5, (k / sheet.w) as f64 + 0.5);
            // From below, left and right change places.
            let [x, y] = if spec.mode == Mode::Ceiling { [-x, y] } else { l.spec.seen(x, y) };
            if x.hypot(y) < ground * 1.5 || x.hypot(y) > far {
                continue;
            }
            let want = pic.wanted(&p.spec.placement, ground, x, y);
            let sum = if want > 0.95 {
                &mut dark
            } else if want < 0.05 {
                &mut lit
            } else {
                continue;
            };
            *sum = (sum.0 + f64::from(*bright), sum.1 + 1);
        }
    }
    (dark.0 / f64::from(dark.1.max(1)), lit.0 / f64::from(lit.1.max(1)))
}

#[test]
fn the_wall_in_the_preview_shows_the_picture_the_right_way_round() {
    // A shape with nothing the same left and right or above and below.
    let flag = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><path d="M10 5h12v90h-12zM22 5h65v30h-65z"/></svg>"#;
    let source = Source::data_url("flag.svg", flag.as_bytes());
    let mut spec = Spec::default();
    spec.placement.width = 700.0;
    let (dark, lit) = contrast(&spec, &source, 60.0, 420.0);
    assert!(lit > 0.15 && dark < lit * 0.35, "dark {dark}, lit {lit}");
    // Seen from below, the ceiling's picture reads the right way too.
    let mut up = Spec::default();
    start(&mut up, Mode::Ceiling);
    up.placement.width = 1500.0;
    let (dark, lit) = contrast(&up, &source, 1.0, 800.0);
    assert!(lit > 0.15 && dark < lit * 0.35, "ceiling: dark {dark}, lit {lit}");
    // Over both walls of a corner, from where the viewer stands.
    let mut fold = Spec::default();
    start(&mut fold, Mode::Corner);
    let (dark, lit) = contrast(&fold, &source, 90.0, 190.0);
    assert!(lit > 0.15 && dark < lit * 0.35, "corner: dark {dark}, lit {lit}");
}

#[test]
fn pictures_are_read_as_the_app_reads_them() {
    let p = picture::read(HOUSE.as_bytes()).unwrap();
    // 200 by 140 units at 4 px each, with a pixel of border.
    assert!((800..=804).contains(&p.w) && (560..=564).contains(&p.h), "{} x {}", p.w, p.h);
    let mid = p.ink[p.h / 2 * p.w + p.w / 2];
    assert!(mid > 0.99 && p.ink[0] < 0.01, "dark house {mid}, light corner");
    // Drawn in white on nothing it is meant as a silhouette.
    let white = HOUSE.replace("<path", "<path fill='#fff'");
    assert_eq!(picture::read(white.as_bytes()).unwrap(), p);
    // The same through a PNG.
    let rgb: Vec<u8> = p.ink.iter().flat_map(|v| [255 - (v * 255.0) as u8; 3]).collect();
    let q = picture::read(&picture::png(p.w, p.h, &rgb)).unwrap();
    assert!(q.w.abs_diff(p.w) <= 2 && q.h.abs_diff(p.h) <= 2);
}

#[test]
fn pictures_that_do_not_work_say_why_and_leave_the_lamp_as_it_was() {
    let c = ctx("bad", "en");
    let mut panel = opened(&c, None);
    click(&mut panel, "kind:forest");
    let before = panel.state.clone();
    let empty = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"/>"#;
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><text y="9">Hi</text></svg>"#;
    let white = picture::png(4, 4, &[255; 48]);
    for (name, bytes, says) in [
        ("broken.png", &b"\x89PNG\r\n\x1a\nnope"[..], "could not be read"),
        ("words.txt", b"no picture", "could not be read"),
        ("nothing.jpg", b"", "could not be read"),
        ("empty.svg", empty.as_bytes(), "no dark areas"),
        ("text.svg", text.as_bytes(), "only text"),
        ("white.png", &white, "no dark areas"),
    ] {
        let e = pick(&mut panel, name, bytes);
        let toast = e.iter().any(|e| matches!(e, Effect::Toast { text, .. } if text.contains(says)));
        assert!(toast, "{name}: {e:?}");
        assert_eq!(panel.state, before, "{name}");
        whole(&panel, name);
    }
    // A good one after them: lies on the wall, and its text is missed.
    let both = HOUSE.replace("</svg>", "<text y='9'>Hi</text></svg>");
    pick(&mut panel, "house.svg", both.as_bytes());
    assert_eq!(panel.state.spec.placement.layout, Layout::Flat);
    assert!(texts(&panel.view()).iter().any(|t| t.contains("text in this SVG is missing")));
    assert_eq!(panel.project().title(), "Lamp house");
    cleanup(&c);
}

#[test]
fn a_drag_moves_the_picture_with_the_pointer() {
    let c = ctx("drag", "en");
    let mut panel = opened(&c, None);
    let drag = |panel: &mut Panel, from: [f32; 2], to: [f32; 2]| {
        panel.event(Event::Canvas { id: "wall".into(), change: CanvasChange::Drag { from, to } })
    };
    // Reported from its start each time, not from the last place.
    drag(&mut panel, [100.0, 100.0], [120.0, 90.0]);
    drag(&mut panel, [100.0, 100.0], [150.0, 70.0]);
    let p = &panel.state.spec.placement;
    assert_eq!((p.x, p.y), (50.0, 30.0), "right and up");
    drag(&mut panel, [10.0, 10.0], [0.0, 10.0]);
    assert_eq!(panel.state.spec.placement.x, 40.0, "the next drag goes on from there");
    // One job at a time; the last place is worked out when it ends.
    let job = format!("preview:{}", panel.job.clone().unwrap());
    let e = panel.event(Event::JobFinished { job, result: Some(json!({})), error: None });
    assert!(matches!(e[..], [Effect::StartJobs { .. }]), "{e:?}");
    run_jobs(&mut panel, e);
    // Round the lamp it turns with the pointer: a quarter clockwise.
    click(&mut panel, "kind:skyline");
    let Some((w, h)) = panel.view().root.walk().into_iter().find_map(|n| match n {
        Node::Canvas(c) => Some((c.width, c.height)),
        _ => None,
    }) else {
        panic!("no canvas")
    };
    drag(&mut panel, [w / 2.0, h / 2.0 - 100.0], [w / 2.0 + 100.0, h / 2.0]);
    assert!((panel.state.spec.placement.rotation + 90.0).abs() < 1e-3);
    cleanup(&c);
}

#[test]
fn the_canvas_shows_the_picture_where_the_lamp_throws_it() {
    let c = ctx("canvas", "en");
    let state = |mode, kind| {
        let mut s = State { source: Source::Pattern(Pattern { kind, seed: 1, detail: 0.4 }), ..State::default() };
        start(&mut s.spec, mode);
        lay(&mut s.spec, &s.source);
        serde_json::to_string(&s).unwrap()
    };
    for mode in [Mode::Wall, Mode::Corner, Mode::Ceiling] {
        for kind in KINDS {
            let panel = Panel::new(Some(&state(mode, kind)), c.clone());
            let view = panel.view();
            let shapes = view.root.walk().into_iter().find_map(|n| match n {
                Node::Canvas(c) => Some(c.shapes.len()),
                _ => None,
            });
            let n = shapes.unwrap();
            eprintln!(
                "{mode:?} {}: {n} shapes, {} KB",
                kind_id(kind),
                serde_json::to_string(&view).unwrap().len() / 1024
            );
            assert!((10..6000).contains(&n), "{mode:?} {}: {n} shapes", kind_id(kind));
        }
    }
    let panel = opened(&c, None);
    let view = panel.view();
    let canvas =
        view.root.walk().into_iter().find_map(|n| if let Node::Canvas(c) = n { Some(c) } else { None }).unwrap();
    let inside = |s: &Shape| match s {
        Shape::Line { points, .. } => points.iter().all(|p| (0.0..=canvas.width).contains(&p[0])),
        _ => true,
    };
    assert!(canvas.shapes.iter().all(inside), "how far the lamp reaches is in the picture");
    cleanup(&c);
}

#[test]
fn every_text_is_there_in_both_languages() {
    let c = ctx("languages", "de");
    let mut panel = opened(&c, None);
    click(&mut panel, "more");
    let same = ["Mandala", "Skyline", "Name", "LED", "USB-C", "Tiny", "Kobra", "Ø", "×", ""];
    let mut seen = 0;
    for mode in ["wall", "corner", "ceiling"] {
        change(&mut panel, "mode", json!(mode));
        for layout in ["flat", "ring"] {
            change(&mut panel, "layout", json!(layout));
            for part in [None, Some("part:0")] {
                part.map(|p| click(&mut panel, p));
                let mut of = |lang: &str| {
                    panel.ctx.info.language = lang.into();
                    texts(&panel.view())
                };
                let (de, en) = (of("de"), of("en"));
                assert_eq!(de.len(), en.len());
                for (d, e) in de.iter().zip(&en) {
                    let neutral = |t: &str| {
                        same.contains(&t)
                            || t.chars().all(|c| !c.is_alphabetic())
                            || t.ends_with(" mm")
                            || t.ends_with(" AA")
                    };
                    assert!(d != e || neutral(d), "{d:?} is the same in both languages");
                }
                seen += de.len();
            }
            click(&mut panel, "part:all");
        }
    }
    assert!(seen > 500);
    cleanup(&c);
}

#[test]
fn the_state_survives_a_restart_and_an_older_one_opens() {
    let c = ctx("state", "en");
    let mut panel = opened(&c, None);
    pick(&mut panel, "house.svg", HOUSE.as_bytes());
    change(&mut panel, "size", json!(500));
    change(&mut panel, "step", json!(2));
    change(&mut panel, "show", json!("lamp"));
    let again = Panel::new(Some(&panel.snapshot()), c.clone());
    assert_eq!((&again.state, &again.preview), (&panel.state, &panel.preview), "shown at once, without a job");
    assert_eq!(again.state.show, Show::Lamp);
    whole(&again, "after a restart");
    for old in [r#"{"name":"x"}"#, r#"{"step":77,"spec":{"half":1}}"#, "{}", "not json"] {
        whole(&opened(&c, Some(old)), old);
    }
    cleanup(&c);
}

#[test]
fn files_open_in_the_panel() {
    let c = ctx("open", "en");
    let state = |e: Vec<Effect>| match &e[..] {
        [Effect::OpenPanel { state: Some(s), .. }] => s.clone(),
        _ => panic!("{e:?}"),
    };
    let s = state(crate::open("Haus.SVG", HOUSE.as_bytes()).unwrap());
    let panel = opened(&c, Some(&s));
    assert_eq!(panel.project().title(), "Lamp Haus");
    assert!(panel.snapshot().len() < 4000, "the picture is a file, not part of the state");
    // What the standalone app saves: every field of the spec, and the picture as a data URL.
    let mut spec = json!(Spec::default());
    spec["sides"] = json!(6);
    let Source::Image { url, .. } = Source::data_url("h.svg", HOUSE.as_bytes()) else { unreachable!() };
    let file = json!({"app": "shadowgrove", "version": 1, "spec": spec, "source": {"type": "image", "name": "h.svg", "url": url}});
    let panel = opened(&c, Some(&state(crate::open("a.shadowgrove.json", file.to_string().as_bytes()).unwrap())));
    assert_eq!(panel.state.spec.sides, 6);
    whole(&panel, "the app's project");
    // A file from outside may not name one on this computer.
    let sly = json!({"app": "shadowgrove", "source": {"type": "image", "name": "x", "path": "/etc/hostname"}});
    for bad in [
        sly.to_string(),
        r#"{"app":"other","source":{"type":"pattern","kind":"tree","seed":1,"detail":0}}"#.into(),
        "{".into(),
    ] {
        assert!(crate::open("x.shadowgrove.json", bad.as_bytes()).is_err(), "{bad}");
    }
    cleanup(&c);
}

#[test]
fn the_tools_answer_and_their_jobs_make_files() {
    let c = ctx("tools", "en");
    let call = |name: &str, args: Value| tools::call(name, &args.to_string(), &c);
    let (options, ..) = call("options", json!({})).unwrap();
    assert_eq!(options["printers"][0]["name"], "Kobra");
    let lamp = json!({"name": "House", "svg": HOUSE, "spec": {"mode": "corner", "placement": {"width": 500}}});
    let (r, bundle, png) = call("preview", lamp.clone()).unwrap();
    assert!(bundle.is_none() && png.unwrap().starts_with(b"\x89PNG"));
    assert_eq!(r["report"]["loose_bits_that_fall_off"], 0);
    let (_, bundle, _) = call("generate", lamp).unwrap();
    let job = bundle.unwrap().job.unwrap();
    // As Meshgrove hands it on: through JSON, in an instance of its own.
    let r = crate::jobs::run(&job.kind, &job.params.to_string(), &c).unwrap();
    let b: Bundle = serde_json::from_value(r["bundle"].clone()).unwrap();
    assert_eq!((b.folder.as_deref(), b.target), (Some("Shadowgrove/House"), None));
    let text = std::fs::read_to_string(c.out.join("House.shadowgrove.json")).unwrap();
    let p = Project::parse(&text).unwrap();
    assert_eq!((p.spec.mode, p.spec.placement.width, p.spec.led_height), (Mode::Corner, 500.0, 180.0));
    let (_, bundle, _) = call("test_print", json!({"switch_hole": 16})).unwrap();
    let job = bundle.unwrap().job.unwrap();
    crate::jobs::run(&job.kind, &job.params.to_string(), &c).unwrap();
    assert!(std::fs::read_to_string(c.out.join("Test print.md")).unwrap().contains("push button (16 mm)"));
    for (args, says) in [
        (json!({}), "svg, pattern or project"),
        (json!({"svg": "<svg"}), "could not be read"),
        (json!({"pattern": {"kind": "tree"}, "spec": {"placement": {"wdith": 5}}}), "wdith"),
        (json!({"pattern": {"kind": "cat"}}), "pattern"),
        (json!({"pattern": {"kind": "tree"}, "spec": {"half": "wide"}}), "spec"),
    ] {
        let e = call("generate", args.clone()).unwrap_err();
        assert!(matches!(&e, tools::ToolError::Invalid(t) if t.contains(says)), "{args}: {e:?}");
    }
    cleanup(&c);
}

/// What a user can do in a view.
fn actions(view: &View) -> Vec<Event> {
    let mut out = Vec::new();
    for n in view.root.walk() {
        let mut set = |id: &String, value: Value| out.push(Event::Changed { id: id.clone(), value });
        match n {
            Node::Button { id, enabled: true, .. } if id != "make" && id != "test" => {
                out.push(Event::Click { id: id.clone() })
            }
            Node::Image { id: Some(id), .. } | Node::MeshPicture { id: Some(id), .. } => {
                out.push(Event::Click { id: id.clone() })
            }
            Node::Radio { id, options, .. } | Node::Select { id, options, .. } => {
                options.iter().for_each(|o| set(id, json!(o.value)))
            }
            Node::Checkbox { id, checked, .. } => set(id, json!(!checked)),
            Node::Tabs { id, tabs, .. } => (0..tabs.len()).for_each(|i| set(id, json!(i))),
            Node::Slider { id, min, max, .. } => [*min, *max].into_iter().for_each(|v| set(id, json!(v))),
            Node::NumberInput { id, min: Some(lo), max: Some(hi), .. } => {
                [*lo, *hi, (lo + hi) / 3.0, lo - 5.0, hi * 3.0].into_iter().for_each(|v| set(id, json!(v)))
            }
            Node::MeshView { dimensions, .. } => {
                for d in dimensions {
                    if let Some([lo, hi]) = d.edit {
                        [lo, hi, 0.0].into_iter().for_each(|v| set(&d.id, json!(v)));
                    }
                }
            }
            Node::TextInput { id, .. } => ["", "Ölkanne/Ä:*", "  "].into_iter().for_each(|v| set(id, json!(v))),
            Node::Canvas(c) => out.push(Event::Canvas {
                id: c.id.clone(),
                change: CanvasChange::Drag { from: [c.width / 3.0, c.height / 2.0], to: [c.width * 2.0, 0.0] },
            }),
            _ => {}
        }
    }
    out
}

fn walk_about(seed: u64) {
    let c = ctx(&format!("walk-{seed}"), "de");
    let mut panel = opened(&c, None);
    // Together the walks start with every kind of lamp in every step.
    change(&mut panel, "mode", json!(["wall", "corner", "ceiling"][seed as usize % 3]));
    change(&mut panel, "step", json!(seed % 4));
    let mut state = seed.wrapping_mul(0x5eed_b0c5);
    for round in 0..23 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let all = actions(&panel.view());
        let event = all[(state >> 33) as usize % all.len()].clone();
        let after = format!("walk {seed}, round {round}, {event:?}");
        // Several changes for one preview, as fast hands do.
        let e = panel.event(event);
        if round % 3 == 2 || panel.job.is_none() {
            run_jobs(&mut panel, e);
        } else if let Some(key) = panel.job.clone() {
            let jobs = e.into_iter().filter(|e| matches!(e, Effect::StartJobs { .. })).collect::<Vec<_>>();
            if jobs.is_empty() {
                // Its job is still on its way: it ends now.
                let p = panel.project();
                let _ = preview::compute(&p, &key, &c);
                let done = Event::JobFinished { job: format!("preview:{key}"), result: Some(json!({})), error: None };
                send(&mut panel, done);
            } else {
                run_jobs(&mut panel, jobs);
            }
        }
        whole(&panel, &after);
        assert!(!texts(&panel.view()).iter().any(|t| t.contains("NaN")), "{after}");
    }
    cleanup(&c);
}

#[test]
fn clicking_about_keeps_the_panel_whole() {
    // Many short walks rather than few long ones: they run side by side.
    std::thread::scope(|s| (1..=12).for_each(|seed| drop(s.spawn(move || walk_about(seed)))));
}

#[test]
fn what_became_of_the_files_is_said() {
    let c = ctx("said", "de");
    let mut panel = Panel::new(None, c.clone());
    let e = panel.event(Event::BundleFinished { title: "Lampe".into(), outcome: BundleOutcome::Refused });
    assert!(matches!(&e[..], [Effect::Toast { text, .. }] if text.contains("Einstellungen")));
    assert!(panel.event(Event::Unknown).is_empty());
    cleanup(&c);
}

/// Draws the tiles of step 1: `cargo test draw_the_tiles -- --ignored`, then build again.
#[test]
#[ignore = "writes assets/tiles"]
fn draw_the_tiles() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/tiles");
    for kind in KINDS {
        let mut p = make(&Pattern { kind, seed: 1, detail: 0.4 });
        if kind.ring() {
            // A strip is long: its first part says enough.
            let w = (p.h * 3 / 2).min(p.w);
            p.ink = p.ink.chunks(p.w).flat_map(|r| r[..w].to_vec()).collect();
            p.w = w;
        }
        std::fs::write(dir.join(format!("{}.png", kind_id(kind))), picture::tile(&p, 160, 120)).unwrap();
    }
    let plus = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 160 120"><path d="M20 14h120v92h-120zM26 20v80h108v-80z" fill-rule="evenodd"/><path d="M30 96l32-40 22 26 14-16 32 30z"/><circle cx="106" cy="42" r="10"/></svg>"#;
    std::fs::write(dir.join("own.png"), picture::tile(&picture::read(plus.as_bytes()).unwrap(), 160, 120)).unwrap();
}
