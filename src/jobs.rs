//! The background jobs: the panel's preview, a lamp's files, and the test print. Those that make
//! files write them into the staging folder and answer with the bundle for them.

use std::path::Path;

use meshgrove_plugin_api::Bundle;
use meshgrove_plugin_api::bundle::{BundleItem, BundleList, ListKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shadowgrove_core::{Part, Spec, base, export};

use crate::host::Ctx;
use crate::lang::{self, num, tf, tr};
use crate::preview::{self, Row};
use crate::project::{Project, file_name};

fn yes() -> bool {
    true
}

/// The panel's preview. It names the key: worked out again here it could differ, as JSON does not
/// keep every last digit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Preview {
    pub project: Project,
    pub key: String,
}

/// A lamp's files, and where they go.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Make {
    pub project: Project,
    /// Leave out the base: it is printed already.
    #[serde(default)]
    pub only_shade: bool,
    #[serde(default = "yes")]
    pub print_list: bool,
    /// Into the import folder instead of `Shadowgrove/<name>`.
    #[serde(default)]
    pub inbox: bool,
    /// A folder the user picked; the files go into one of their own below it.
    #[serde(default)]
    pub target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Test {
    #[serde(default)]
    pub spec: Spec,
    #[serde(default)]
    pub inbox: bool,
    #[serde(default)]
    pub target: Option<String>,
}

/// Empties the staging folder: every file in it goes into the library with the next bundle.
fn clear(out: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(out)?;
    for e in std::fs::read_dir(out)?.flatten() {
        if e.path().is_dir() { std::fs::remove_dir_all(e.path())? } else { std::fs::remove_file(e.path())? }
    }
    Ok(())
}

/// Writes parts and texts, and says where they go.
fn bundle(
    title: &str,
    place: (bool, Option<&str>),
    parts: &[&Part],
    texts: &[(String, String)],
    ctx: &Ctx,
) -> Result<(Bundle, Vec<Row>), String> {
    let err = |e: std::io::Error| e.to_string();
    let stem = file_name(title);
    clear(&ctx.out).map_err(err)?;
    let mut items = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if crate::host::cancelled() {
            return Err(tr("Abgebrochen", "Cancelled").into());
        }
        crate::host::progress(0.75 + 0.25 * i as f32 / parts.len() as f32, tr("Dateien", "files"));
        let path = format!("{stem} - {}.stl", part_name(&p.name));
        std::fs::write(ctx.out.join(&path), export::stl(&p.printed())).map_err(err)?;
        items.push(BundleItem { path, quantity: p.count });
    }
    for (name, text) in texts {
        std::fs::write(ctx.out.join(name), text).map_err(err)?;
    }
    let rows: Vec<Row> = parts.iter().map(|p| Row::of(p, [f64::MAX; 3])).collect();
    let (inbox, target) = place;
    let folder = match (inbox, target) {
        (true, _) => None,
        (_, Some(_)) => Some(stem),
        _ => Some(format!("Shadowgrove/{stem}")),
    };
    let bundle = Bundle {
        title: title.into(),
        summary: Some(tf!("{} Teile, höchstens {} g", "{} parts, {} g at most", items.len(), num(grams(&rows), 0))),
        folder,
        target: target.filter(|_| !inbox).map(str::to_owned),
        lists: vec![BundleList { name: title.into(), kind: ListKind::Print, items }],
        ..Bundle::default()
    };
    Ok((bundle, rows))
}

pub(crate) fn grams(rows: &[Row]) -> f64 {
    rows.iter().map(|r| r.grams * f64::from(r.count)).sum()
}

pub(crate) fn generate(m: &Make, ctx: &Ctx) -> Result<Value, String> {
    // What a job or tool is handed is checked like what the panel makes.
    let p = Project::new(&m.project.name, &m.project.spec, &m.project.source).with(&m.project.pile);
    let l = preview::lamp(&p, None)?;
    let parts: Vec<&Part> =
        l.real().zip(&l.facts.parts).filter(|(_, r)| r.shade || !m.only_shade).map(|(p, _)| p).collect();
    let title = p.title();
    let texts = [
        // shortcut: English like the standalone app's, translate it in the engine for both
        (format!("{} - ASSEMBLY.md", file_name(&title)), export::assembly(&l.spec, &parts)),
        (format!("{}.shadowgrove.json", file_name(&title)), p.file()?),
    ];
    let (mut bundle, rows) = bundle(&title, (m.inbox, m.target.as_deref()), &parts, &texts, ctx)?;
    if !m.print_list {
        bundle.lists.clear();
    }
    Ok(json!({"bundle": bundle, "parts": rows, "report": report(&l.facts)}))
}

/// What the AI hears about a lamp.
pub(crate) fn report(f: &preview::Facts) -> Value {
    json!({
        "bridges": f.bridges,
        "of_them_only_to_share_the_weight": f.braces,
        "heavy_pieces_held_by_too_little": f.weak,
        "loose_bits_that_fall_off": f.loose,
        "share_of_picture_hidden_behind_base": (f.behind_base * 100.0).round() / 100.0,
        "share_of_picture_out_of_reach": (f.out_of_reach * 100.0).round() / 100.0,
        "too_large_for_bed": f.parts.iter().filter(|r| !r.fits).map(|r| &r.name).collect::<Vec<_>>(),
        "svg_text_left_out": f.text,
        "letters_missing_in_the_font": f.lacks,
    })
}

pub(crate) fn test_print(t: &Test, ctx: &Ctx) -> Result<Value, String> {
    let spec = t.spec.clone().sanitized().0;
    let title = tr("Testdruck", "Test print");
    let texts = [(format!("{title}.md"), export::test_note(&spec))];
    let part = base::test_print(&spec);
    let (bundle, rows) = bundle(title, (t.inbox, t.target.as_deref()), &[&part], &texts, ctx)?;
    Ok(json!({"bundle": bundle, "parts": rows}))
}

pub(crate) fn run(kind: &str, params: &str, ctx: &Ctx) -> Result<Value, String> {
    lang::set(&ctx.info);
    let bad = |e: serde_json::Error| format!("bad parameters for {kind}: {e}");
    match kind {
        "preview" => {
            let p: Preview = serde_json::from_str(params).map_err(bad)?;
            preview::compute(&p.project, &p.key, ctx).map(|f| json!({"parts": f.parts.len()}))
        }
        "generate" => generate(&serde_json::from_str(params).map_err(bad)?, ctx),
        "test" => test_print(&serde_json::from_str(params).map_err(bad)?, ctx),
        _ => Err(format!("no job {kind:?}")),
    }
}

/// The engine's part names in the user's language.
pub(crate) fn part_name(name: &str) -> String {
    if let Some(n) = name.strip_prefix("Side ") {
        return tf!("Seite {}", "Side {}", n);
    }
    // A corner lamp has a half for each wall.
    for (end, de, en) in [(" left", "links", "left"), (" right", "rechts", "right")] {
        if let Some(n) = name.strip_suffix(end) {
            return format!("{} {}", part_name(n), tr(de, en));
        }
    }
    match name {
        "Base" => tr("Sockel", "Base"),
        "Cover" => tr("Deckel", "Cover"),
        "Cover picture" => tr("Deckelbild", "Cover picture"),
        "Stem" => tr("Schaft", "Stem"),
        "Light cage" => tr("Lichtkäfig", "Light cage"),
        "Cap" => tr("Kappe", "Cap"),
        "Cap picture" => tr("Kappenbild", "Cap picture"),
        "Magnet frame" => tr("Magnetrahmen", "Magnet frame"),
        "Shade" => tr("Schirm", "Shade"),
        "Picture disc" => tr("Bildscheibe", "Picture disc"),
        "LED plate" => tr("LED-Platte", "LED plate"),
        "LED seat" => tr("LED-Aufnahme", "LED seat"),
        "Tube foot" => tr("Rohrfuß", "Tube foot"),
        "LED plug" => tr("LED-Stopfen", "LED plug"),
        "Test print" => tr("Testplatte", "Test plate"),
        other => other,
    }
    .into()
}
