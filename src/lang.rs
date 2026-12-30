//! The panel speaks Meshgrove's language: German, or English for anything else. Both texts stand
//! side by side where they are used, so none can go missing.

use std::cell::Cell;

thread_local! {
    static GERMAN: Cell<bool> = const { Cell::new(false) };
    static IMPERIAL: Cell<bool> = const { Cell::new(false) };
}

/// Takes what Meshgrove reports; called whenever the plugin is about to speak.
pub(crate) fn set(info: &meshgrove_plugin_api::HostInfo) {
    GERMAN.set(info.language.starts_with("de"));
    IMPERIAL.set(info.imperial);
}

pub(crate) fn german() -> bool {
    GERMAN.get()
}

/// The text for the current language.
pub(crate) fn tr<'a>(de: &'a str, en: &'a str) -> &'a str {
    if german() { de } else { en }
}

/// `format!` for the current language: both literals take the same arguments.
macro_rules! tf {
    ($de:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::lang::german() { format!($de $(, $arg)*) } else { format!($en $(, $arg)*) }
    };
}
pub(crate) use tf;

/// A number with the language's decimal sign.
pub(crate) fn num(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    if german() { s.replace('.', ",") } else { s }
}

/// Width × depth × height in the user's units.
pub(crate) fn size3(s: [f64; 3]) -> String {
    let (k, unit, decimals) = if IMPERIAL.get() { (25.4, "in", 2) } else { (1.0, "mm", 0) };
    let f = |v: f64| num(v / k, decimals);
    format!("{} × {} × {} {unit}", f(s[0]), f(s[1]), f(s[2]))
}
