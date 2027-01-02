//! Shadowgrove as a Meshgrove plugin: lamps whose shade throws a picture as a shadow, on the same
//! engine as the standalone app.
//!
//! `panel`, `tools` and `jobs` are plain Rust, tested natively; only the glue below needs wasm.

// Natively only the tests use the crate.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

mod host;
mod jobs;
mod lang;
mod layers;
mod panel;
mod picture;
mod preview;
mod project;
#[cfg(test)]
mod tests;
mod tools;
mod wall;

use meshgrove_plugin_api::ui::Effect;
use meshgrove_plugin_api::{API_VERSION, FileType, Manifest, PanelDef, Permission};

use crate::project::{Project, Source};

const PANEL: &str = "main";

pub(crate) fn manifest() -> Manifest {
    let file = |pattern: &str, description: &str| FileType {
        pattern: pattern.into(),
        description: description.into(),
        ..FileType::default()
    };
    let mut file_types = vec![file("*.shadowgrove.json", "Shadowgrove project")];
    file_types.extend(picture::EXTENSIONS.map(|e| file(&format!("*.{e}"), "Picture for a shadow lamp")));
    Manifest {
        id: "shadowgrove".into(),
        name: "Shadowgrove".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        api: API_VERSION.into(),
        description: "Lamps to print whose shade throws a picture of your choice as a shadow: on the wall, in a \
                      corner or on the ceiling."
            .into(),
        license: Some("MIT OR Apache-2.0".into()),
        permissions: vec![Permission::AiTools, Permission::Bundles],
        panels: vec![PanelDef { id: PANEL.into(), title: "Shadowgrove".into() }],
        file_types,
        ..Manifest::default()
    }
}

/// Opens a project or a picture: the panel with it.
pub(crate) fn open(name: &str, bytes: &[u8]) -> Result<Vec<Effect>, String> {
    let state = if name.to_lowercase().ends_with(".json") {
        let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        panel::State::of(&Project::parse(text)?)
    } else {
        if bytes.len() > picture::MAX_BYTES {
            return Err(picture::read(bytes, false).err().unwrap_or_default());
        }
        panel::State::of(&Project::new("", &Default::default(), &Source::data_url(name, bytes, false)))
    };
    let state = serde_json::to_string(&state).map_err(|e| e.to_string())?;
    Ok(vec![Effect::OpenPanel { panel: PANEL.into(), state: Some(state) }])
}

#[cfg(target_arch = "wasm32")]
mod glue {
    use std::cell::RefCell;

    use meshgrove_plugin_api::guest::{self, Guest, GuestPanel, Image, MeshData, PluginError, ToolOutput};
    use meshgrove_plugin_api::ui::Event;

    use crate::host::Ctx;
    use crate::panel::Panel;
    use crate::tools::ToolError;

    struct Shadowgrove;

    struct MainPanel(RefCell<Panel>);

    impl Guest for Shadowgrove {
        type Panel = MainPanel;

        fn manifest() -> String {
            guest::json(&crate::manifest())
        }

        fn list_tools() -> String {
            guest::json(&crate::tools::defs())
        }

        fn call_tool(name: String, args: String) -> Result<ToolOutput, PluginError> {
            match crate::tools::call(&name, &args, &Ctx::plugin()) {
                Ok((result, bundle, png)) => {
                    let mut out = guest::tool_output(&result, bundle.as_ref());
                    out.images.extend(png.map(|data| Image { mime: "image/png".into(), data }));
                    Ok(out)
                }
                Err(ToolError::Invalid(e)) => Err(PluginError::Invalid(e)),
                Err(ToolError::Failed(e)) => Err(PluginError::Failed(e)),
            }
        }

        fn run_job(kind: String, params: String) -> Result<String, PluginError> {
            let r = crate::jobs::run(&kind, &params, &Ctx::plugin());
            if crate::host::cancelled() {
                return Err(PluginError::Cancelled);
            }
            r.map(|v| guest::json(&v)).map_err(PluginError::Failed)
        }

        fn open_file(name: String, bytes: Vec<u8>) -> Result<String, PluginError> {
            crate::lang::set(&guest::info());
            crate::open(&name, &bytes).map(|e| guest::effects(&e)).map_err(PluginError::Invalid)
        }
    }

    impl GuestPanel for MainPanel {
        fn new(_id: String, state: Option<String>) -> MainPanel {
            MainPanel(RefCell::new(Panel::new(state.as_deref(), Ctx::plugin())))
        }

        fn render(&self) -> String {
            guest::json(&self.0.borrow().view())
        }

        fn event(&self, event: String) -> String {
            // An event of a newer Meshgrove: nothing to do.
            let Ok(event) = serde_json::from_str::<Event>(&event) else { return guest::effects(&[]) };
            guest::effects(&self.0.borrow_mut().event(event))
        }

        fn mesh(&self, key: String) -> Option<MeshData> {
            self.0.borrow().mesh(&key).map(Into::into)
        }

        fn snapshot(&self) -> String {
            self.0.borrow().snapshot()
        }
    }

    meshgrove_plugin_api::export_plugin!(Shadowgrove);
}
