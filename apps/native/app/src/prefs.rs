//! UI preferences that are not library data: the sidebar sort and the last Settings page, in
//! `<data>/ui.json` (Electron kept them in localStorage). Owner: ui-main.

use aperto_core::model::{Sort, SortOrder};
// The app crate has no serde_json of its own yet; GPUI's copy is the same crate.
use gpui_kit::private::serde_json::{self, Value, json};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prefs {
    pub sort: Sort,
    /// The Settings page shown last, by its key (`library`, `runtimes`, …); Settings owns the keys.
    pub settings_page: Option<String>,
}

const ORDERS: [(SortOrder, &str); 4] = [
    (SortOrder::Name, "name"),
    (SortOrder::Plays, "plays"),
    (SortOrder::LastPlayed, "lastPlayed"),
    (SortOrder::Added, "added"),
];

/// The saved preferences, or the defaults when the file is missing or unreadable.
pub fn load(data_dir: &Path) -> Prefs {
    let Ok(text) = std::fs::read_to_string(data_dir.join("ui.json")) else { return Prefs::default() };
    let value: Value = serde_json::from_str(&text).unwrap_or_default();
    let order = ORDERS.iter().find(|(_, key)| value["sort"].as_str() == Some(key)).map(|(order, _)| *order);
    Prefs {
        sort: order.map_or_else(Sort::default, |order| Sort { order, reversed: value["sortReversed"] == true }),
        settings_page: value["settingsPage"].as_str().map(String::from),
    }
}

/// Writes the preferences; a failure is only logged (they are conveniences).
pub fn save(data_dir: &Path, prefs: &Prefs) {
    let order = ORDERS.iter().find(|(order, _)| *order == prefs.sort.order).map_or("name", |(_, key)| key);
    let value = json!({ "sort": order, "sortReversed": prefs.sort.reversed, "settingsPage": prefs.settings_page });
    let text = serde_json::to_string_pretty(&value).unwrap_or_default();
    if let Err(error) = aperto_core::store::atomic_write(&data_dir.join("ui.json"), text.as_bytes(), 0o644, None) {
        log::warn!("Could not save ui.json: {error:#}");
    }
}

/// Changes one preference and saves.
pub fn update(data_dir: &Path, change: impl FnOnce(&mut Prefs)) {
    let mut prefs = load(data_dir);
    change(&mut prefs);
    save(data_dir, &prefs);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_sort_and_settings_page_and_falls_back_to_name_a_to_z() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Prefs::default());
        update(dir.path(), |prefs| prefs.sort = Sort { order: SortOrder::LastPlayed, reversed: true });
        update(dir.path(), |prefs| prefs.settings_page = Some("runtimes".into()));
        let prefs = load(dir.path());
        assert_eq!(prefs.sort, Sort { order: SortOrder::LastPlayed, reversed: true });
        assert_eq!(prefs.settings_page.as_deref(), Some("runtimes"));
        std::fs::write(dir.path().join("ui.json"), "{ broken").unwrap();
        assert_eq!(load(dir.path()), Prefs::default());
    }
}
