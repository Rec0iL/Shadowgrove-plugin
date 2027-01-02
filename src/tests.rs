use std::path::PathBuf;

use meshgrove_plugin_api::ui::{BundleOutcome, CanvasChange, Effect, Event, Node, Shape, View};
use meshgrove_plugin_api::{Bundle, HostInfo, PrinterInfo};
use serde_json::{Value, json};
use shadowgrove_core::Spec;
use shadowgrove_core::patterns::{Pattern, make};
use shadowgrove_core::spec::{Cells, Layout, LedKind, Mode, Power, SwitchKind};

use crate::host::Ctx;
use crate::layers::Joins;
use crate::panel::{Panel, Show, State};
use crate::project::{Font, KINDS, Project, Source, kind_id, lay, start};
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

fn pick_as(panel: &mut Panel, id: &str, name: &str, bytes: &[u8]) -> Vec<Effect> {
    let path = panel.ctx.data.join("picked").join(name);
    std::fs::write(&path, bytes).unwrap();
    let path = path.to_string_lossy().into_owned();
    send(panel, Event::FilePicked { id: id.into(), name: name.into(), path })
}

fn pick(panel: &mut Panel, name: &str, bytes: &[u8]) -> Vec<Effect> {
    pick_as(panel, "picture", name, bytes)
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
    change(&mut panel, "magnets", json!(true));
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
    change(&mut panel, "magnets", json!(true));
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
    for id in ["magnets", "clear_tube", "frame_tabs"] {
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
    assert!(fields.contains("\"selected\":\"diamond\"") && !fields.contains("\"hidden\""), "it starts as a diamond");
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
fn every_kind_of_switch_and_socket_can_be_set() {
    let c = ctx("switch", "en");
    let mut panel = opened(&c, None);
    change(&mut panel, "step", json!(1));
    change(&mut panel, "switch", json!("6"));
    change(&mut panel, "switch_hole", json!(5.2));
    let s = &panel.state.spec;
    assert!((s.switch_hole - 5.2).abs() < 1e-9 && (s.switch_head - 9.2).abs() < 1e-9, "the head goes along");
    whole(&panel, "a small toggle switch");
    change(&mut panel, "switch_kind", json!("slot"));
    for (id, value) in [("slot_width", 13.0), ("slot_height", 8.5), ("slot_rim", 1.0)] {
        change(&mut panel, id, json!(value));
    }
    change(&mut panel, "power", json!("usb_c"));
    for (id, width) in [("board_20", 20.0), ("plate", 20.0), ("board_21", 21.5)] {
        change(&mut panel, "usb", json!(id));
        assert_eq!(panel.state.spec.usb_width, width);
        whole(&panel, id);
        let chosen = |n: &Node| matches!(n, Node::Radio { id: i, selected, .. } if i == "usb" && selected == id);
        assert!(panel.view().root.walk().into_iter().any(chosen), "{id} is shown as chosen");
    }
    let s = &panel.state.spec;
    assert_eq!((s.switch_kind, s.slot_width, s.slot_height, s.slot_rim), (SwitchKind::Slot, 13.0, 8.5, 1.0));
    bundle_of(&click(&mut panel, "make"));
    let guide = files(&c).into_iter().find(|n| n.ends_with("ASSEMBLY.md")).unwrap();
    let guide = std::fs::read_to_string(c.out.join(guide)).unwrap();
    assert!(guide.contains("13 x 8.5 mm cutout") && guide.contains("21.5 x 12.5 mm"), "{guide}");
    cleanup(&c);
}

/// A star of six lines, each point a little longer or shorter than it should be.
fn crooked_star() -> String {
    let at = |k: u32| {
        let (s, c) = (f64::from(k % 6) / 6.0 * std::f64::consts::TAU).sin_cos();
        let r = 250.0 * (1.0 + 0.012 * f64::from(7 * (k % 6) + 1).sin());
        format!("{:.2} {:.2}", 300.0 + r * s, 300.0 - r * c)
    };
    let lines: String = (0..6).map(|k| format!("M{}L{}", at(k), at(k + 2))).collect();
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 600"><path d="{lines}" stroke="#000" stroke-width="36" stroke-linecap="round"/></svg>"##
    )
}

#[test]
fn a_crooked_star_is_evened_out_unless_the_user_wants_it_as_drawn() {
    // Share of the dark that has nothing opposite it, a sixth of a turn on.
    let unlike = |p: &shadowgrove_core::Picture| {
        let (mx, my) = ((p.w - 1) as f64 / 2.0, (p.h - 1) as f64 / 2.0);
        let (s, c) = (std::f64::consts::TAU / 6.0).sin_cos();
        let (mut dark, mut bad) = (0.0, 0.0);
        for (i, _) in p.ink.iter().enumerate().filter(|(_, v)| **v > 0.5) {
            let (x, y) = ((i % p.w) as f64 - mx, (i / p.w) as f64 - my);
            let (u, v) = ((mx + x * c - y * s).round(), (my + x * s + y * c).round());
            dark += 1.0;
            let there = u >= 0.0 && v >= 0.0 && u < p.w as f64 && v < p.h as f64;
            bad += f64::from(u8::from(!there || p.ink[v as usize * p.w + u as usize] < 0.35));
        }
        bad / dark
    };
    let star = crooked_star();
    let [even, drawn] = [false, true].map(|as_drawn| picture::read(star.as_bytes(), as_drawn).unwrap());
    assert!(even.uneven && drawn.uneven && !picture::read(HOUSE.as_bytes(), false).unwrap().uneven);
    assert!(unlike(&even.picture) < 0.008, "{}", unlike(&even.picture));
    assert!(unlike(&drawn.picture) > 0.02, "{}", unlike(&drawn.picture));

    let c = ctx("even", "de");
    let mut panel = opened(&c, None);
    let asks =
        |p: &Panel| p.view().root.walk().into_iter().any(|n| matches!(n, Node::Checkbox { id, .. } if id == "even"));
    pick(&mut panel, "house.svg", HOUSE.as_bytes());
    assert!(!asks(&panel));
    pick(&mut panel, "star.svg", star.as_bytes());
    assert!(asks(&panel));
    assert_eq!(panel.state.source.load().unwrap().picture, even.picture);
    let _ = panel.event(Event::Changed { id: "even".into(), value: json!(false) });
    assert!(asks(&panel), "also while the preview is worked out");
    change(&mut panel, "even", json!(true));
    change(&mut panel, "even", json!(false));
    assert!(asks(&panel), "it can be switched on again");
    assert_eq!(panel.state.source.load().unwrap().picture, drawn.picture);
    // The project file keeps it, by the name the app uses.
    let file = Project::new("", &panel.state.spec, &panel.state.source).file().unwrap();
    assert!(file.contains("\"as_drawn\":true"));
    assert_eq!(Project::parse(&file).unwrap().source.load().unwrap().picture, drawn.picture);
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
                change(&mut panel, "magnets", json!(true));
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
    let pic = source.load().unwrap().picture.prepared(&p.spec.placement);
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
    let source = Source::data_url("flag.svg", flag.as_bytes(), false);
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
    let p = picture::read(HOUSE.as_bytes(), false).unwrap().picture;
    // 200 by 140 units at 4 px each, with a pixel of border.
    assert!((800..=804).contains(&p.w) && (560..=564).contains(&p.h), "{} x {}", p.w, p.h);
    let mid = p.ink[p.h / 2 * p.w + p.w / 2];
    assert!(mid > 0.99 && p.ink[0] < 0.01, "dark house {mid}, light corner");
    // Drawn in white on nothing it is meant as a silhouette.
    let white = HOUSE.replace("<path", "<path fill='#fff'");
    assert_eq!(picture::read(white.as_bytes(), false).unwrap().picture, p);
    // The same through a PNG.
    let rgb: Vec<u8> = p.ink.iter().flat_map(|v| [255 - (v * 255.0) as u8; 3]).collect();
    let q = picture::read(&picture::png(p.w, p.h, &rgb), false).unwrap().picture;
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
    let same = ["Mandala", "Skyline", "Name", "LED", "USB-C", "Tiny", "Kobra", "Elegant", "Abc", "Ø", "×", ""];
    let mut seen = 0;
    for (id, value) in [("led_kind", "star"), ("cover_picture", "inlay")] {
        change(&mut panel, id, json!(value));
    }
    change(&mut panel, "regular", json!(false));
    for (mode, sides) in [("wall", "4"), ("corner", "0"), ("ceiling", "4")] {
        change(&mut panel, "mode", json!(mode));
        change(&mut panel, "sides", json!(sides));
        // One more picture each time: a text, then a pattern in its place.
        click(&mut panel, "add_text");
        if mode == "corner" {
            click(&mut panel, "kind:mandala");
        }
        change(&mut panel, "words", json!("Abc"));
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
                            || t.ends_with("AA")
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
    let Source::Image { url, .. } = Source::data_url("h.svg", HOUSE.as_bytes(), false) else { unreachable!() };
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
    assert!(std::fs::read_to_string(c.out.join("Test print.md")).unwrap().contains("the switch (16 mm)"));
    for (args, says) in [
        (json!({}), "svg, pattern, text, pictures or project"),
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

const FONT: &[u8] = include_bytes!("../assets/fonts/serif.ttf");

#[test]
fn several_pictures_go_on_one_lamp() {
    let c = ctx("several", "en");
    let mut panel = opened(&c, None);
    change(&mut panel, "surround", json!(true));
    let one = panel.preview.clone();
    // Two files at once come as one event each.
    for name in ["a.svg", "b.svg"] {
        pick_as(&mut panel, "add", name, HOUSE.as_bytes());
    }
    click(&mut panel, "add_text");
    change(&mut panel, "words", json!("Ida & <Ö>\nOma"));
    whole(&panel, "four pictures");
    let labels = |p: &Panel| p.state.all().iter().map(|l| l.source.label()).collect::<Vec<_>>();
    assert_eq!(labels(&panel), ["Tree", "a", "b", "Ida & <Ö> Oma"]);
    assert_ne!(panel.preview, one);
    let all = panel.state.all();
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!((a.placement.on.x, a.placement.on.y), (b.placement.on.x, b.placement.on.y), "side by side");
        }
    }
    // Which one is worked on changes nothing of the lamp.
    let key = panel.preview.clone();
    click(&mut panel, "layer:1");
    assert_eq!((&panel.preview, panel.state.pile.below), (&key, 1));
    change(&mut panel, "joins", json!("cuts"));
    assert_ne!(panel.preview, key);
    assert_eq!(panel.state.all()[1].placement.joins, Joins::Cuts);
    // To the very back: it now says that all round is dark.
    click(&mut panel, "down");
    assert_eq!(labels(&panel), ["a", "Tree", "b", "Ida & <Ö> Oma"]);
    let around = |p: &Panel| p.state.all().iter().map(|l| l.placement.on.surround).collect::<Vec<_>>();
    assert_eq!(around(&panel), [true, false, false, false]);
    click(&mut panel, "remove");
    assert_eq!((labels(&panel).len(), &around(&panel)[..]), (3, &[true, false, false][..]));
    whole(&panel, "the lowest removed");
    change(&mut panel, "surround", json!(false));
    assert_eq!(around(&panel), [false; 3]);

    // One that cannot be read goes again, and the rest stays as it was.
    let before = panel.state.clone();
    let e = pick_as(&mut panel, "add", "bad.png", b"\x89PNG nope");
    assert!(e.iter().any(|e| matches!(e, Effect::Toast { text, .. } if text.contains("could not be read"))), "{e:?}");
    assert_eq!(panel.state, before);
    let e = pick(&mut panel, "bad.png", b"\x89PNG nope");
    assert!(e.iter().any(|e| matches!(e, Effect::Toast { .. })));
    assert_eq!(panel.state, before);

    // On the wall a click picks the one under it, and a drag moves only that one.
    let last = panel.state.all()[2].placement.on.clone();
    let Some((w, h)) = panel.view().root.walk().into_iter().find_map(|n| match n {
        Node::Canvas(c) => Some((c.width, c.height)),
        _ => None,
    }) else {
        panic!("no canvas")
    };
    let at = [w / 2.0 + last.x as f32, h / 2.0 - last.y as f32];
    click(&mut panel, "layer:0");
    let event = |change| Event::Canvas { id: "wall".into(), change };
    send(&mut panel, event(CanvasChange::Click { x: at[0], y: at[1], shape: None }));
    assert_eq!(panel.state.pile.below, 2);
    send(&mut panel, event(CanvasChange::Drag { from: at, to: [at[0] - 15.0, at[1]] }));
    let now = panel.state.all();
    assert!((now[2].placement.on.x - last.x + 15.0).abs() < 1e-3);
    assert_eq!(now[..2], before.all()[..2]);

    // After a restart all of them are there, and so they are in the project file.
    let again = Panel::new(Some(&panel.snapshot()), c.clone());
    assert_eq!((&again.state, &again.preview), (&panel.state, &panel.preview));
    bundle_of(&click(&mut panel, "make"));
    let name = files(&c).into_iter().find(|n| n.ends_with(".shadowgrove.json")).unwrap();
    let p = Project::parse(&std::fs::read_to_string(c.out.join(name)).unwrap()).unwrap();
    let back = opened(&c, Some(&serde_json::to_string(&State::of(&p)).unwrap()));
    assert_eq!(back.project().whole(900.0).unwrap(), panel.project().whole(900.0).unwrap());

    // No more than fit.
    for _ in 0..12 {
        click(&mut panel, "add_text");
    }
    assert_eq!(panel.state.all().len(), crate::layers::MOST);
    let e = pick_as(&mut panel, "add", "c.svg", HOUSE.as_bytes());
    assert!(matches!(&e[..], [Effect::Toast { .. }]) && panel.state.all().len() == crate::layers::MOST);
    whole(&panel, "twelve");
    cleanup(&c);
}

#[test]
fn a_project_of_the_app_comes_and_goes_with_everything_in_it() {
    use base64::Engine as _;
    let c = ctx("there-and-back", "en");
    let font = format!("data:font/ttf;base64,{}", base64::engine::general_purpose::STANDARD.encode(FONT));
    let Source::Image { url, .. } = Source::data_url("h.svg", HOUSE.as_bytes(), false) else { unreachable!() };
    let place = |x: i32, joins: &str| {
        json!({"layout": "flat", "x": x, "y": 90, "width": 200, "rotation": 15, "ring_height": 230, "ring_repeat": 1,
               "invert": false, "surround": false, "threshold": 0.5, "smooth": 0, "joins": joins})
    };
    let mut spec = json!(Spec::default());
    spec["placement"] = place(-50, "either");
    let app = json!({
        "app": "shadowgrove", "version": 1, "spec": spec,
        "source": {"type": "text", "text": "Ida", "font": "script", "own": {"name": "Mine", "url": font}},
        "others": [
            {"source": {"type": "image", "name": "h.svg", "url": url}, "placement": place(10, "adds")},
            {"source": {"type": "text", "text": "Hallo", "font": "stencil"}, "placement": place(70, "covers")},
        ],
        "below": 1
    });
    let p = Project::parse(&app.to_string()).unwrap();
    let all = p.all();
    let ways: Vec<_> = all.iter().map(|l| (l.source.label(), l.placement.joins, l.placement.on.x)).collect();
    let want = [("h", Joins::Adds, 10.0), ("Ida", Joins::Either, -50.0), ("Hallo", Joins::Covers, 70.0)];
    assert_eq!(ways, want.map(|(l, j, x)| (l.to_owned(), j, x)));
    // As the app wrote it, through the panel, where fonts and pictures are files.
    let panel = opened(&c, Some(&serde_json::to_string(&State::of(&p)).unwrap()));
    assert!(panel.snapshot().len() < 8000);
    let out: Value = serde_json::from_str(&panel.project().file().unwrap()).unwrap();
    // 230 and 230.0 are the same number to the app.
    fn plain(v: &Value) -> Value {
        match v {
            Value::Number(n) => json!(n.as_f64()),
            Value::Array(a) => a.iter().map(plain).collect(),
            Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), plain(v))).collect(),
            v => v.clone(),
        }
    }
    for field in ["source", "others", "below"] {
        assert_eq!(plain(&out[field]), plain(&app[field]), "{field}");
    }
    assert_eq!(plain(&out["spec"]["placement"]), plain(&app["spec"]["placement"]));
    assert!(out.get("joins").is_none());

    // Nothing from outside may name a file on this computer, or be too much.
    let bad = |change: fn(&mut Value)| {
        let mut v = app.clone();
        change(&mut v);
        Project::parse(&v.to_string()).is_err()
    };
    assert!(bad(|v| v["others"][0]["source"] = json!({"type": "image", "name": "x", "path": "/etc/hostname"})));
    assert!(bad(|v| v["source"]["own"] = json!({"name": "x", "path": "/etc/hostname"})));
    assert!(bad(|v| v["source"]["text"] = json!("  ")));
    assert!(bad(|v| v["source"]["text"] = json!("x".repeat(201))));
    let mut many = app.clone();
    many["others"] = json!(vec![app["others"][0].clone(); 30]);
    many["below"] = json!(99);
    let many = Project::parse(&many.to_string()).unwrap();
    assert_eq!((many.all().len(), many.pile.below), (12, 11));

    // A corner lamp from before there were other shapes stays a diamond, in a file and in the panel's own state.
    let mut old = json!(Spec::default());
    old["mode"] = json!("corner");
    old["sides"] = json!(6);
    old.as_object_mut().unwrap().remove("pointed");
    let source = json!({"type": "pattern", "kind": "tree", "seed": 1, "detail": 0.4});
    let file = json!({"app": "shadowgrove", "version": 1, "spec": old, "source": source}).to_string();
    let spec = Project::parse(&file).unwrap().spec;
    assert!(spec.pointed && spec.sides == 4);
    let panel = opened(&c, Some(&json!({"spec": old, "source": source}).to_string()));
    assert!(panel.state.spec.pointed && panel.state.spec.sides == 4);
    old["pointed"] = json!(false);
    let file = json!({"app": "shadowgrove", "version": 1, "spec": old, "source": source}).to_string();
    assert_eq!(Project::parse(&file).unwrap().spec.sides, 6, "one of today keeps its shape");
    cleanup(&c);
}

#[test]
fn texts_are_drawn_in_every_font() {
    let c = ctx("texts", "en");
    let mut seen = Vec::new();
    for (font, id) in Font::ALL {
        let r = Source::text("Müßig ÄÖ", font).load().unwrap();
        assert!(!r.lacks && r.em > 50.0 && r.tall() < 0.6, "{id}: {} {}", r.em, r.tall());
        let dark = r.picture.ink.iter().filter(|v| **v > 0.5).count() as f64 / r.picture.ink.len() as f64;
        assert!((0.1..0.8).contains(&dark), "{id}: {dark}");
        assert!(!seen.contains(&r.picture), "{id} looks like another one");
        seen.push(r.picture.clone());
    }
    assert!(Source::text("\u{3042}", Font::Plain).load().is_err(), "nothing to draw");
    assert!(Source::text("A\u{3042}", Font::Plain).load().unwrap().lacks);
    let two = Source::text("Ida\nOma", Font::Serif).load().unwrap();
    assert!(two.tall() > 0.7, "two lines: {}", two.tall());

    let mut panel = opened(&c, None);
    click(&mut panel, "write");
    change(&mut panel, "words", json!("Ida"));
    // Its letters keep their size, whatever is written.
    let size = |p: &Panel| {
        let r = p.state.source.load().unwrap();
        p.state.spec.placement.width * r.em / r.picture.w as f64
    };
    let was = size(&panel);
    change(&mut panel, "words", json!("Ida und Oma Hilde"));
    change(&mut panel, "font", json!("stencil"));
    assert!((size(&panel) - was).abs() < 1e-6);
    change(&mut panel, "words", json!("   "));
    assert_eq!(panel.project().title(), "Lamp Ida und Oma Hilde", "an empty field leaves the last one");
    whole(&panel, "a text");
    // A font of one's own, and files that are none.
    for (bytes, says) in
        [(&b"wOF2 and so on"[..], "TTF or OTF"), (b"nope", "could not be read"), (b"", "could not be read")]
    {
        let e = pick_as(&mut panel, "font", "x.ttf", bytes);
        assert!(matches!(&e[..], [Effect::Toast { text, .. }] if text.contains(says)), "{e:?}");
        whole(&panel, says);
    }
    pick_as(&mut panel, "font", "Mine.ttf", FONT);
    let own = |p: &Panel| matches!(&p.state.source, Source::Text { own: Some(o), .. } if o.name == "Mine");
    assert!(own(&panel) && texts(&panel.view()).contains(&"Mine".to_owned()));
    change(&mut panel, "words", json!("A\u{3042}"));
    assert!(texts(&panel.view()).iter().any(|t| t.contains("lacks some letters")));
    change(&mut panel, "font", json!("plain"));
    assert!(!own(&panel));
    cleanup(&c);
}

#[test]
fn every_shape_works_everywhere_in_any_size() {
    std::thread::scope(|scope| {
        for mode in ["wall", "corner", "ceiling"] {
            scope.spawn(move || {
                let c = ctx(&format!("shapes-{mode}"), "en");
                let mut panel = opened(&c, None);
                change(&mut panel, "mode", json!(mode));
                change(&mut panel, "step", json!(1));
                for sides in ["diamond", "4", "0", "3", "5", "6", "7", "8"] {
                    // Several changes for one preview.
                    let _ = panel.event(Event::Changed { id: "regular".into(), value: json!(true) });
                    change(&mut panel, "sides", json!(sides));
                    let s = &panel.state.spec;
                    assert_eq!((s.sides, s.pointed), (sides.parse().unwrap_or(4), sides == "diamond"));
                    whole(&panel, &format!("{mode} {sides}"));
                    let _ = panel.event(Event::Changed { id: "regular".into(), value: json!(false) });
                    let _ = panel.event(Event::Changed { id: "free_width".into(), value: json!(150) });
                    change(&mut panel, "free_height", json!(190));
                    let after = format!("{mode} {sides} stretched");
                    whole(&panel, &after);
                    // The fields show what is built. A triangle needs more height for what is in its base.
                    let [is, shown] = [panel.project().spec.size(), panel.state.spec.size()];
                    assert!((0..2).all(|k| (is[k] - shown[k]).abs() < 1e-6), "{after}: {is:?} {shown:?}");
                    assert!(sides == "3" || (is[1] - 190.0).abs() < 1e-6, "{after}: {is:?}");
                    let facts = preview::facts(&c.preview_dir(), panel.preview.as_ref().unwrap()).unwrap();
                    assert_eq!(facts.loose, 0, "{after}");
                }
                change(&mut panel, "regular", json!(true));
                assert!(panel.state.spec.regular());
                cleanup(&c);
            });
        }
    });
}

#[test]
fn the_cover_the_cells_and_the_numbers_can_be_set_and_reset() {
    let c = ctx("settings", "en");
    let mut panel = opened(&c, None);
    change(&mut panel, "size", json!(480));
    for (id, value) in [
        ("cover_picture", json!("inlay")),
        ("cap_picture", json!(true)),
        ("cover_depth", json!(3.2)),
        ("side_numbers", json!(true)),
        ("led_kind", json!("star")),
        ("power", json!("aa")),
        ("bridge_width", json!(6)),
    ] {
        change(&mut panel, id, value);
    }
    let s = &panel.state.spec;
    assert!(s.cap_picture && s.side_numbers && s.cells == Cells::Aa && s.power == Power::Battery);
    assert_eq!((s.cover_depth, s.bridge_width), (3.2, 6.0));
    change(&mut panel, "step", json!(1));
    whole(&panel, "every setting");
    change(&mut panel, "magnets", json!(true));
    change(&mut panel, "only_shade", json!(true));
    bundle_of(&click(&mut panel, "make"));
    let names = files(&c);
    for part in ["Cover", "Cover picture", "Cap", "Cap picture"] {
        assert!(names.iter().any(|n| n.ends_with(&format!(" - {part}.stl"))), "{part} in {names:?}");
    }
    change(&mut panel, "power", json!("usb_c"));
    click(&mut panel, "reset");
    let mut fresh = Spec { bed: panel.state.spec.bed, ..Spec::default() };
    start(&mut fresh, Mode::Wall);
    fresh.placement = panel.state.spec.placement.clone();
    assert_eq!((&panel.state.spec, panel.state.spec.placement.width), (&fresh, 480.0), "the picture stays");
    cleanup(&c);
}

#[test]
fn an_assistant_mixes_pictures_too() {
    let c = ctx("tools-mix", "en");
    let call = |name: &str, args: Value| tools::call(name, &args.to_string(), &c);
    let args = json!({"name": "Door", "spec": {"sides": 6, "side_numbers": true}, "pictures": [
        {"svg": HOUSE, "placement": {"width": 700, "surround": true}},
        {"text": "Ida", "font": "script", "joins": "cuts", "placement": {"y": 200}},
        {"pattern": {"kind": "stars"}},
    ]});
    let (_, bundle, _) = call("generate", args).unwrap();
    let job = bundle.unwrap().job.unwrap();
    crate::jobs::run(&job.kind, &job.params.to_string(), &c).unwrap();
    let text = std::fs::read_to_string(c.out.join("Door.shadowgrove.json")).unwrap();
    let all = Project::parse(&text).unwrap().all();
    assert_eq!(all.len(), 3);
    assert!(all[0].placement.on.surround && all[0].placement.on.width == 700.0);
    assert_eq!((all[1].placement.joins, all[1].placement.on.y), (Joins::Cuts, 200.0));
    // The project goes in again as it came out.
    let (r, _, png) = call("preview", json!({"project": serde_json::from_str::<Value>(&text).unwrap()})).unwrap();
    assert!(r["name"] == "Door" && png.is_some());
    let one = json!({"text": "Hi"});
    for (args, says) in [
        (json!({"text": ""}), "letters"),
        (json!({"pictures": [one, {}]}), "give svg"),
        (json!({"pictures": [one, {"text": "x", "placement": {"wdith": 5}}]}), "wdith"),
        (json!({"pictures": [one], "spec": {"placement": {"x": 5}}}), "its own placement"),
        (json!({"pictures": vec![one.clone(); 13]}), "at most 12"),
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
            Node::Canvas(c) => {
                let (w, h) = (c.width, c.height);
                let drag = CanvasChange::Drag { from: [w / 3.0, h / 2.0], to: [w * 2.0, 0.0] };
                let click = CanvasChange::Click { x: w * 0.6, y: h * 0.4, shape: None };
                out.extend([drag, click].map(|change| Event::Canvas { id: c.id.clone(), change }));
            }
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
    std::fs::write(
        dir.join("own.png"),
        picture::tile(&picture::read(plus.as_bytes(), false).unwrap().picture, 160, 120),
    )
    .unwrap();
}
