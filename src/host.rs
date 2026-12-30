//! What the plugin needs from Meshgrove besides the panel calls. Inside Meshgrove these are the
//! host's; in the native tests a folder of the test's and no-ops, so everything runs there too.

use std::path::PathBuf;

use meshgrove_plugin_api::HostInfo;

/// The folders and facts of one instance.
#[derive(Debug, Clone)]
pub(crate) struct Ctx {
    pub info: HostInfo,
    /// The plugin's own folder.
    pub data: PathBuf,
    /// The staging folder of a bundle.
    pub out: PathBuf,
}

impl Ctx {
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn plugin() -> Ctx {
        Ctx { info: meshgrove_plugin_api::guest::info(), data: "/data".into(), out: "/out".into() }
    }

    pub(crate) fn preview_dir(&self) -> PathBuf {
        self.data.join("preview")
    }

    /// The printer called `name`, or the main one: its name and bed.
    pub(crate) fn printer(&self, name: Option<&str>) -> (String, [f64; 3]) {
        let all = &self.info.printers;
        match name.and_then(|n| all.iter().find(|p| p.name == n)).or(all.first()) {
            // Meshgrove's numbers are f32: back to the µm they were typed in.
            Some(p) => (p.name.clone(), p.bed.map(|v| (f64::from(v) * 1000.0).round() / 1000.0)),
            None => ("250 × 250 × 250".into(), [250.0; 3]),
        }
    }
}

pub(crate) fn progress(fraction: f32, message: &str) {
    #[cfg(target_arch = "wasm32")]
    meshgrove_plugin_api::guest::host::progress(fraction, message);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (fraction, message);
}

/// Whether the user stopped what is running.
pub(crate) fn cancelled() -> bool {
    #[cfg(target_arch = "wasm32")]
    return meshgrove_plugin_api::guest::host::cancelled();
    #[cfg(not(target_arch = "wasm32"))]
    false
}
