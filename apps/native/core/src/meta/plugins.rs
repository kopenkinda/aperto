//! RPG Maker MV/MZ plugin lists, with the crash-safe backup protocol, and the getPixel fix (spec:
//! metadata.md §8). Owner: meta.

use crate::Aperto;
use crate::error::{Context, Result, anyhow, bail};
use crate::model::{Backup, Game, MANAGED_PLUGINS};
use crate::store::{atomic_write, sha256_hex};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    /// Its `js/plugins/<name>.js` is not there.
    pub missing: bool,
}

/// A game's plugin list (managed plugins left out). `hash` guards every edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginList {
    pub hash: String,
    pub plugins: Vec<Plugin>,
    pub can_restore: bool,
    /// Changed outside Aperto since its last write: editing is paused.
    pub conflict: bool,
    pub cheat_menu: bool,
}

pub(super) const PIXEL_FIX: &str = "Aperto_PixelFix";
pub(super) const CHEAT_MENU: &str = "Cheat_Menu";

/// Aperto's getPixel fix: non-finite coordinates read black instead of throwing.
const PIXEL_FIX_SOURCE: &str = r##"// Added by Aperto. Newer Chromium throws when a game reads a pixel at a non-finite position,
// which some MV and MZ games do; such reads return black instead.
(() => {
  const getPixel = Bitmap.prototype.getPixel;
  Bitmap.prototype.getPixel = function (x, y) {
    if (!Number.isFinite(x) || !Number.isFinite(y)) return "#000000";
    return getPixel.call(this, x, y);
  };
})();
"##;

/// The raw entries of a plugin list.
type Entries = Vec<Map<String, Value>>;

/// A plugins.js split into the code around the list and the list's raw entries (fields Aperto
/// does not use are kept and written back).
struct Configuration {
    file: PathBuf,
    folder: PathBuf,
    source: String,
    hash: String,
    mode: u32,
    prefix: String,
    suffix: String,
    plugins: Entries,
}

impl Configuration {
    fn with(&self, plugins: &[Map<String, Value>]) -> String {
        let list = serde_json::to_string_pretty(plugins).expect("JSON values");
        format!("{}{list}{}", self.prefix, self.suffix)
    }
}

fn name_of(plugin: &Map<String, Value>) -> &str {
    plugin["name"].as_str().unwrap_or_default()
}

fn enabled(plugin: &Map<String, Value>) -> bool {
    plugin["status"] == true
}

const CUSTOM: &str = "This game uses a custom plugin configuration. Aperto only edits standard MV/MZ plugin lists.";

/// Reads a `var $plugins = [...]` file without executing it.
fn parse_plugins(source: &str) -> Result<(String, Entries, String)> {
    static FILE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\x{FEFF}?(?:\s+|//[^\r\n]*(?:\r?\n|$)|/\*[\s\S]*?\*/)*(?:var|let|const)\s+\$plugins\s*=\s*)(\[[\s\S]*\])(\s*;?\s*)$")
            .expect("valid pattern")
    });
    let captures = FILE.captures(source).ok_or_else(|| anyhow!(CUSTOM))?;
    // Lists that are not plain JSON (a trailing comma, single quotes) are custom too.
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(&captures[2]) else { bail!(CUSTOM) };
    let plugins = entries
        .into_iter()
        .map(|entry| match entry {
            Value::Object(plugin)
                if plugin.get("name").is_some_and(Value::is_string)
                    && plugin.get("status").is_some_and(Value::is_boolean)
                    && plugin.get("description").is_none_or(Value::is_string)
                    && plugin.get("parameters").is_some_and(Value::is_object) =>
            {
                Ok(plugin)
            }
            _ => Err(anyhow!(CUSTOM)),
        })
        .collect::<Result<Vec<_>>>()?;
    if plugins.len() > 5000 {
        bail!("This plugin list is too large.");
    }
    Ok((captures[1].to_string(), plugins, captures[3].to_string()))
}

/// The folder holding an MV/MZ export's `js` folder (Windows deployments keep it in `www`).
pub(super) fn rpg_maker_folder(game: &Game) -> Option<PathBuf> {
    let root = Path::new(&game.root);
    [root.to_path_buf(), root.join("www")]
        .into_iter()
        .find(|folder| folder.join("js/rpg_core.js").exists() || folder.join("js/rmmz_core.js").exists())
}

fn read_configuration(game: &Game) -> Result<Configuration> {
    let folder = rpg_maker_folder(game)
        .ok_or_else(|| anyhow!("Plugin toggles are available for RPG Maker MV/MZ exports only."))?;
    let file = folder.join("js/plugins.js");
    let info = fs::symlink_metadata(&file);
    let regular = info.as_ref().is_ok_and(|info| info.is_file() && info.len() <= 4 * 1024 * 1024)
        && fs::canonicalize(&file).is_ok_and(|real| real == file);
    let (true, Ok(info)) = (regular, info) else {
        bail!("Plugin configuration must be a regular file inside the game folder, no larger than 4 MB.");
    };
    let source = String::from_utf8_lossy(&fs::read(&file)?).into_owned();
    let (prefix, plugins, suffix) = parse_plugins(&source)?;
    Ok(Configuration {
        hash: sha256_hex(source.as_bytes()),
        mode: info.permissions().mode() & 0o777,
        file,
        folder,
        source,
        prefix,
        suffix,
        plugins,
    })
}

/// A plugin's `js/plugins/<name>.js`, if it is a file inside the export folder.
fn plugin_file(folder: &Path, name: &str) -> Option<PathBuf> {
    let folder = fs::canonicalize(folder).ok()?;
    let file = fs::canonicalize(folder.join(format!("js/plugins/{name}.js"))).ok()?;
    (file.starts_with(&folder) && file != folder && file.is_file()).then_some(file)
}

fn backup_of(core: &Aperto, id: &str) -> Option<Backup> {
    core.store.read(|library| library.backups.iter().find(|backup| backup.game_id == id).cloned())
}

/// Written by Aperto (or by a write it was making): anything else is an outside change.
fn known(backup: &Backup, hash: &str) -> bool {
    backup.original == hash || backup.last_written == hash || backup.pending.as_deref() == Some(hash)
}

/// The list and the configuration it was read from; `None` when not an MV/MZ export.
fn listing(core: &Aperto, game: &Game) -> Result<Option<(Configuration, PluginList)>> {
    if rpg_maker_folder(game).is_none() {
        return Ok(None);
    }
    let configuration = read_configuration(game)?;
    let backup = backup_of(core, &game.id);
    let conflict = backup.as_ref().is_some_and(|backup| !known(backup, &configuration.hash));
    let list = PluginList {
        hash: configuration.hash.clone(),
        plugins: game_plugins(&configuration)
            .map(|(_, plugin)| Plugin {
                name: name_of(plugin).to_string(),
                description: plugin.get("description").and_then(Value::as_str).unwrap_or_default().to_string(),
                enabled: enabled(plugin),
                missing: name_of(plugin).is_empty() || plugin_file(&configuration.folder, name_of(plugin)).is_none(),
            })
            .collect(),
        can_restore: backup.as_ref().is_some_and(|backup| !conflict && configuration.hash != backup.original),
        conflict,
        cheat_menu: configuration.plugins.iter().any(|plugin| name_of(plugin) == CHEAT_MENU && enabled(plugin)),
    };
    Ok(Some((configuration, list)))
}

/// The game's own plugins with their index in the whole list (Aperto's are switches instead).
fn game_plugins(configuration: &Configuration) -> impl Iterator<Item = (usize, &Map<String, Value>)> {
    configuration.plugins.iter().enumerate().filter(|(_, plugin)| !MANAGED_PLUGINS.contains(&name_of(plugin)))
}

/// `None` when the game is not an MV/MZ export.
pub fn plugins(core: &Aperto, id: &str) -> Result<Option<PluginList>> {
    let game = core.game(id)?;
    Ok(listing(core, &game)?.map(|(_, list)| list))
}

/// Turns one plugin (index in [`PluginList::plugins`]) on or off.
pub fn toggle_plugin(core: &Aperto, id: &str, hash: &str, index: usize, enabled: bool) -> Result<PluginList> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    core.idle(id)?;
    change_plugins(core, &game, hash, Change::Toggle { index, enabled })
}

/// Puts back the exact original plugins.js.
pub fn restore_plugins(core: &Aperto, id: &str, hash: &str) -> Result<PluginList> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    core.idle(id)?;
    change_plugins(core, &game, hash, Change::Restore)
}

/// Saves `pixelFix`, then adds or removes the fix.
pub fn set_pixel_fix(core: &Aperto, id: &str, enabled: bool) -> Result<Option<PluginList>> {
    let _lock = core.lock(id)?;
    core.game(id)?;
    core.idle(id)?;
    core.store.update(|library| {
        super::linking::listed_mut(library, id)?.pixel_fix = Some(enabled);
        Ok(())
    })?;
    pixel_fix(core, &core.game(id)?)
}

/// Before every NW.js launch: adds or removes the getPixel fix as the setting says (launch logs
/// failures and goes on).
pub fn apply_pixel_fix(core: &Aperto, game: &Game) -> Result<()> {
    pixel_fix(core, game).map(drop)
}

/// Makes the list match the game's setting. A list changed outside Aperto is left alone, as
/// plugin edits are.
fn pixel_fix(core: &Aperto, game: &Game) -> Result<Option<PluginList>> {
    let Some((configuration, list)) = listing(core, game)? else { return Ok(None) };
    let wanted = game.pixel_fix_on();
    let has = configuration.plugins.iter().any(|plugin| name_of(plugin) == PIXEL_FIX && enabled(plugin));
    if list.conflict || wanted == has {
        return Ok(Some(list));
    }
    let file = configuration.folder.join(format!("js/plugins/{PIXEL_FIX}.js"));
    if wanted {
        atomic_write(&file, PIXEL_FIX_SOURCE.as_bytes(), 0o644, None)?;
    }
    let next = change_plugins(core, game, &list.hash, Change::Managed { name: PIXEL_FIX, enabled: wanted })?;
    if !wanted && !originally_has(core, game, PIXEL_FIX)? {
        let _ = fs::remove_file(file);
    }
    Ok(Some(next))
}

/// `<data>/plugin-backups/<id>/original.js` ("Show backup").
pub fn backup_file(core: &Aperto, id: &str) -> Result<PathBuf> {
    crate::store::owned_path(&core.data_dir, "plugin-backups", id).map(|folder| folder.join("original.js"))
}

/// Whether the game's list from before Aperto changed it has this plugin (files the game
/// shipped stay when Aperto's switch turns it off).
pub(super) fn originally_has(core: &Aperto, game: &Game, name: &str) -> Result<bool> {
    let Ok(source) = fs::read_to_string(backup_file(core, &game.id)?) else {
        return Ok(read_configuration(game)?.plugins.iter().any(|plugin| name_of(plugin) == name));
    };
    Ok(parse_plugins(&source).map_or(true, |(_, plugins, _)| plugins.iter().any(|plugin| name_of(plugin) == name)))
}

pub(super) enum Change {
    /// `index` in the game's own plugins.
    Toggle {
        index: usize,
        enabled: bool,
    },
    /// Aperto's own plugin: the fix goes first, so plugins that replace getPixel later still
    /// wrap it; the cheat menu goes last, as its install instructions say.
    Managed {
        name: &'static str,
        enabled: bool,
    },
    Restore,
}

/// Writes a change to plugins.js. The backup record says which hashes Aperto wrote; `pending`
/// is set before the file is replaced, so a crash between the two is not taken for an outside
/// change.
pub(super) fn change_plugins(core: &Aperto, game: &Game, expected: &str, change: Change) -> Result<PluginList> {
    let configuration = read_configuration(game)?;
    if configuration.hash != expected {
        bail!("The plugin configuration changed. Refresh the list before editing it.");
    }
    let backup = backup_of(core, &game.id);
    if backup.as_ref().is_some_and(|backup| !known(backup, &configuration.hash)) {
        bail!(
            "The plugin configuration was changed outside Aperto. Your backup is preserved. Restore or reconcile it manually before making further changes."
        );
    }
    let backup_file = backup_file(core, &game.id)?;
    let (next, backup) = match change {
        Change::Restore => {
            let Some(backup) = backup else { bail!("There is no original configuration to restore.") };
            const DAMAGED: &str = "The plugin backup is damaged. The game configuration has not been changed.";
            let next = fs::read_to_string(&backup_file).context(DAMAGED)?;
            if sha256_hex(next.as_bytes()) != backup.original {
                bail!(DAMAGED);
            }
            (next, backup)
        }
        Change::Managed { name, enabled } => {
            let mut plugins: Vec<_> =
                configuration.plugins.iter().filter(|plugin| name_of(plugin) != name).cloned().collect();
            if enabled {
                let Value::Object(entry) =
                    json!({"name": name, "status": true, "description": "Added by Aperto", "parameters": {}})
                else {
                    unreachable!()
                };
                let at = if name == PIXEL_FIX { 0 } else { plugins.len() };
                plugins.insert(at, entry);
            }
            (configuration.with(&plugins), first_backup(&configuration, &backup_file, backup, &game.id)?)
        }
        Change::Toggle { index, enabled } => {
            let Some((index, selected)) = game_plugins(&configuration).nth(index) else {
                bail!("That plugin is no longer in the list.");
            };
            if enabled && plugin_file(&configuration.folder, name_of(selected)).is_none() {
                bail!("Plugin file is missing.");
            }
            let mut plugins = configuration.plugins.clone();
            plugins[index].insert("status".into(), Value::Bool(enabled));
            (configuration.with(&plugins), first_backup(&configuration, &backup_file, backup, &game.id)?)
        }
    };
    let written = sha256_hex(next.as_bytes());
    core.store.update(|library| {
        library.backups.retain(|item| item.game_id != game.id);
        library.backups.push(Backup { pending: Some(written.clone()), ..backup.clone() });
        Ok(())
    })?;
    let unchanged = || {
        if read_configuration(game)?.hash != expected {
            bail!("The configuration changed while saving. No game changes were written.");
        }
        Ok(())
    };
    atomic_write(&configuration.file, next.as_bytes(), configuration.mode, Some(&unchanged))?;
    core.store.update(|library| {
        for item in library.backups.iter_mut().filter(|item| item.game_id == game.id) {
            item.last_written = written.clone();
            item.pending = None;
        }
        Ok(())
    })?;
    // read_configuration above confirmed an MV/MZ export, so the list exists.
    listing(core, game)?
        .map(|(_, list)| list)
        .ok_or_else(|| anyhow!("Plugin toggles are available for RPG Maker MV/MZ exports only."))
}

/// Keeps the game's original plugin list before Aperto first changes it.
fn first_backup(configuration: &Configuration, file: &Path, backup: Option<Backup>, id: &str) -> Result<Backup> {
    if let Some(backup) = backup {
        return Ok(backup);
    }
    match fs::read(file) {
        Ok(old) if sha256_hex(&old) != configuration.hash => {
            bail!("An older plugin backup already exists. Resolve it before editing this game.")
        }
        Ok(_) => {}
        Err(_) => atomic_write(file, configuration.source.as_bytes(), 0o600, None)?,
    }
    Ok(Backup {
        game_id: id.to_string(),
        original: configuration.hash.clone(),
        last_written: configuration.hash.clone(),
        pending: None,
        extra: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;

    const ID: &str = "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10";
    const ORIGINAL: &str = "// Generated by RPG Maker.\nvar $plugins =\n[{\"name\":\"Lighting\",\"status\":true,\"description\":\"Lighting effects\",\"parameters\":{\"intensity\":\"2\"},\"custom\":\"keep\"},{\"name\":\"Weather\",\"status\":false,\"description\":\"\",\"parameters\":{}}];\n";

    struct Fixture {
        _dir: tempfile::TempDir,
        data: PathBuf,
        core: std::sync::Arc<Aperto>,
        /// The export folder (`www` of a Windows deployment).
        www: PathBuf,
    }

    impl Fixture {
        fn new() -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            // The game's root is stored resolved (`/var` is `/private/var`).
            let base = fs::canonicalize(dir.path()).unwrap();
            let folder = base.join("The Quiet Valley");
            let www = folder.join("www");
            fs::create_dir_all(www.join("js/plugins")).unwrap();
            fs::write(www.join("js/rpg_core.js"), "// MV fixture").unwrap();
            fs::write(www.join("js/plugins.js"), ORIGINAL).unwrap();
            fs::write(www.join("js/plugins/Lighting.js"), "// plugin").unwrap();
            fs::write(www.join("js/plugins/Weather.js"), "// plugin").unwrap();
            let data = base.join("data");
            let core = Aperto::open(&data).unwrap();
            core.store
                .update(|library| {
                    library.games.push(Game {
                        id: ID.into(),
                        folder: folder.to_string_lossy().into(),
                        root: folder.to_string_lossy().into(),
                        name: "The Quiet Valley".into(),
                        added_at: model::now_iso(),
                        ..Game::default()
                    });
                    Ok(())
                })
                .unwrap();
            Fixture { _dir: dir, data, core, www }
        }

        fn source(&self) -> String {
            fs::read_to_string(self.www.join("js/plugins.js")).unwrap()
        }

        fn list(&self) -> PluginList {
            plugins(&self.core, ID).unwrap().unwrap()
        }
    }

    fn hash(text: &str) -> String {
        sha256_hex(text.as_bytes())
    }

    #[test]
    fn toggles_only_the_status_in_www_and_restores_the_exact_original_after_a_restart() {
        let game = Fixture::new();
        let list = game.list();
        let names: Vec<_> = list.plugins.iter().map(|plugin| (plugin.name.as_str(), plugin.missing)).collect();
        assert_eq!(names, [("Lighting", false), ("Weather", false)]);

        let list = toggle_plugin(&game.core, ID, &list.hash, 0, false).unwrap();
        let source = game.source();
        let entries: Value =
            serde_json::from_str(&source[source.find('[').unwrap()..=source.rfind(']').unwrap()]).unwrap();
        assert_eq!(
            entries[0],
            json!({"name": "Lighting", "status": false, "description": "Lighting effects", "parameters": {"intensity": "2"}, "custom": "keep"})
        );
        assert!(list.can_restore);
        let list = toggle_plugin(&game.core, ID, &list.hash, 1, true).unwrap();

        let reopened = Aperto::open(&game.data).unwrap();
        restore_plugins(&reopened, ID, &list.hash).unwrap();
        assert_eq!(game.source(), ORIGINAL);
    }

    #[test]
    fn refuses_another_command_while_the_game_is_busy() {
        let game = Fixture::new();
        let _busy = game.core.lock(ID).unwrap();
        let error = toggle_plugin(&game.core, ID, &hash(ORIGINAL), 0, false).unwrap_err();
        assert_eq!(error.to_string(), "An operation for this game is already in progress.");
        assert_eq!(game.source(), ORIGINAL);
    }

    #[test]
    fn adds_the_pixel_fix_first_and_removes_it_with_its_file() {
        let game = Fixture::new();
        let fix = game.www.join("js/plugins/Aperto_PixelFix.js");
        let list = set_pixel_fix(&game.core, ID, true).unwrap().unwrap();
        assert_eq!(list.plugins.len(), 2, "managed plugins are left out");
        let source = game.source();
        assert!(source.find(PIXEL_FIX).unwrap() < source.find("Lighting").unwrap());
        assert!(fs::read_to_string(&fix).unwrap().contains("Bitmap.prototype.getPixel"));
        // The toggle index counts only the game's own plugins.
        toggle_plugin(&game.core, ID, &list.hash, 1, true).unwrap();
        assert_eq!(game.list().plugins.iter().map(|plugin| plugin.enabled).collect::<Vec<_>>(), [true, true]);

        set_pixel_fix(&game.core, ID, false).unwrap();
        assert!(!game.source().contains(PIXEL_FIX));
        assert!(!fix.exists());
        assert_eq!(game.core.game(ID).unwrap().pixel_fix, Some(false));
    }

    #[test]
    fn refuses_stale_edits_and_outside_changes() {
        let game = Fixture::new();
        let list = toggle_plugin(&game.core, ID, &hash(ORIGINAL), 0, false).unwrap();
        let error = toggle_plugin(&game.core, ID, &hash(ORIGINAL), 1, true).unwrap_err();
        assert_eq!(error.to_string(), "The plugin configuration changed. Refresh the list before editing it.");

        let changed = ORIGINAL.replace("Lighting effects", "Updated by game patch");
        fs::write(game.www.join("js/plugins.js"), &changed).unwrap();
        assert!(game.list().conflict);
        let error = restore_plugins(&game.core, ID, &hash(&changed)).unwrap_err();
        assert!(error.to_string().contains("changed outside Aperto"), "{error}");
        assert_eq!(game.source(), changed);
        assert!(list.can_restore);
    }

    #[test]
    fn a_write_interrupted_before_its_record_is_still_restorable() {
        let game = Fixture::new();
        let list = toggle_plugin(&game.core, ID, &hash(ORIGINAL), 0, false).unwrap();
        game.core
            .store
            .update(|library| {
                let backup = &mut library.backups[0];
                backup.last_written = backup.original.clone();
                backup.pending = Some(list.hash.clone());
                Ok(())
            })
            .unwrap();
        let reopened = Aperto::open(&game.data).unwrap();
        restore_plugins(&reopened, ID, &list.hash).unwrap();
        assert_eq!(game.source(), ORIGINAL);
    }

    #[test]
    fn never_runs_custom_scripts_or_enables_a_missing_plugin() {
        let error = parse_plugins(r#"var $plugins = (() => { throw new Error("executed"); })();"#).unwrap_err();
        assert_eq!(error.to_string(), CUSTOM);
        let game = Fixture::new();
        fs::remove_file(game.www.join("js/plugins/Weather.js")).unwrap();
        assert!(game.list().plugins[1].missing);
        assert!(toggle_plugin(&game.core, ID, &hash(ORIGINAL), 1, true).is_err());
        assert_eq!(game.source(), ORIGINAL);
    }
}
