//! Library-wide settings, other one-field edits (Electron commands of the same names), and the
//! sidebar's collections. Owned by the integrator.

use crate::Aperto;
use crate::error::{Result, bail};
use crate::model::{Collection, Filters, HookEvent, Site, StoreSite};
use std::sync::Arc;

/// Saves the games folder as picked (`None` stops using it; games stay). The caller then runs a
/// requested scan (`scan::scan_games_folder(core, true)`), as "Choose" does.
pub fn set_games_folder(core: &Aperto, folder: Option<String>) -> Result<()> {
    core.store.update(|library| {
        library.games_folder = folder;
        Ok(())
    })
}

/// Terminal bundle id; `None` is automatic.
pub fn set_terminal(core: &Aperto, terminal: Option<String>) -> Result<()> {
    core.store.update(|library| {
        library.terminal = terminal;
        Ok(())
    })
}

/// A blank script removes the hook; otherwise it is stored as typed.
pub fn set_hook(core: &Aperto, event: HookEvent, script: &str) -> Result<()> {
    let script = (!script.trim().is_empty()).then(|| script.to_string());
    core.store.update(|library| {
        library.hooks.get_or_insert_default().set(event, script);
        Ok(())
    })
}

/// One default place for Windows games: a wrapper clears the bottle and the other way round;
/// both `None` is "Nowhere chosen".
pub fn set_default_place(core: &Aperto, bottle: Option<String>, wrapper: Option<String>) -> Result<()> {
    core.store.update(|library| {
        library.default_bottle = if wrapper.is_some() { None } else { bottle };
        library.default_wrapper = wrapper;
        Ok(())
    })
}

/// Sites shown on game pages, stored deduped in display order. The UI sends the saved list
/// (`link_sites` or `[steam]`) with one site added or removed, so hidden adult sites keep theirs.
pub fn set_link_sites(core: &Aperto, sites: &[Site]) -> Result<()> {
    let sites = Site::ALL.into_iter().filter(|site| sites.contains(site)).collect();
    core.store.update(|library| {
        library.link_sites = Some(sites);
        Ok(())
    })
}

/// Coding agents left out of game pages, by command.
pub fn set_hidden_agents(core: &Aperto, agents: &[String]) -> Result<()> {
    let mut hidden: Vec<String> = Vec::new();
    for agent in agents {
        if !hidden.contains(agent) {
            hidden.push(agent.clone());
        }
    }
    core.store.update(|library| {
        library.hidden_agents = Some(hidden);
        Ok(())
    })
}

/// Shows F95zone and DLsite. Steam's owned list leaves adult games out while it is off, so its
/// cached list is dropped; turning it on checks for updates if the last check is stale.
pub fn set_adult_content(core: &Arc<Aperto>, on: bool) -> Result<()> {
    core.store.update(|library| {
        library.adult_content = Some(on);
        Ok(())
    })?;
    core.stores.forget_owned(StoreSite::Steam);
    // DLsite only counts as signed in with adult content on.
    core.background("DLsite account", |core| crate::accounts::verify(core, StoreSite::Dlsite));
    if on {
        core.background("update check", crate::meta::updates::check_updates_if_stale);
    }
    Ok(())
}

/// Stars or unstars a game.
pub fn set_favorite(core: &Aperto, id: &str, favorite: bool) -> Result<()> {
    let _lock = core.lock(id)?;
    core.game(id)?;
    core.store.update(|library| {
        if let Some(game) = library.game_mut(id) {
            game.favorite = Some(favorite);
        }
        Ok(())
    })
}

/// Adds a collection and returns its id: hand-picked with `games`, or dynamic with `filter`.
pub fn create_collection(core: &Aperto, name: &str, games: Vec<String>, filter: Option<Filters>) -> Result<String> {
    let name = collection_name(name)?;
    let id = uuid::Uuid::new_v4().to_string();
    core.store.update(|library| {
        library.collections.push(Collection { id: id.clone(), name, games, filter, private: false });
        Ok(())
    })?;
    Ok(id)
}

pub fn rename_collection(core: &Aperto, id: &str, name: &str) -> Result<()> {
    let name = collection_name(name)?;
    core.store.update(|library| {
        if let Some(collection) = library.collections.iter_mut().find(|collection| collection.id == id) {
            collection.name = name;
        }
        Ok(())
    })
}

/// A private collection and its games stay out of sight until the app shows private collections.
pub fn set_collection_private(core: &Aperto, id: &str, private: bool) -> Result<()> {
    core.store.update(|library| {
        if let Some(collection) = library.collections.iter_mut().find(|collection| collection.id == id) {
            collection.private = private;
        }
        Ok(())
    })
}

/// Removes the collection only; its games stay in the library.
pub fn delete_collection(core: &Aperto, id: &str) -> Result<()> {
    core.store.update(|library| {
        library.collections.retain(|collection| collection.id != id);
        Ok(())
    })
}

/// Adds a game to a hand-picked collection, or takes it out.
pub fn set_in_collection(core: &Aperto, collection: &str, game: &str, member: bool) -> Result<()> {
    core.store.update(|library| {
        if let Some(collection) = library.collections.iter_mut().find(|found| found.id == collection) {
            collection.games.retain(|id| id != game);
            if member {
                collection.games.push(game.to_string());
            }
        }
        Ok(())
    })
}

fn collection_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        bail!("Enter a collection name between 1 and 80 characters.");
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HookEvent;

    #[test]
    fn keeps_one_default_place_ordered_link_sites_and_blank_hooks_removed() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        set_default_place(&core, Some("Steam".into()), None).unwrap();
        set_default_place(&core, Some("Steam".into()), Some("Games".into())).unwrap();
        let library = core.library();
        assert_eq!((library.default_bottle, library.default_wrapper.as_deref()), (None, Some("Games")));
        set_link_sites(&core, &[Site::Dlsite, Site::Steam, Site::Dlsite]).unwrap();
        assert_eq!(core.library().link_sites.unwrap(), [Site::Steam, Site::Dlsite]);
        set_hook(&core, HookEvent::GameEnd, "open -a Slack").unwrap();
        set_hook(&core, HookEvent::GameEnd, "   ").unwrap();
        assert_eq!(core.library().hook(HookEvent::GameEnd), None);
    }

    #[test]
    fn keeps_collections_across_a_reopen() {
        use crate::model::{Filters, Kind};
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        let picked = create_collection(&core, " Weekend ", vec!["a".into()], None).unwrap();
        let filter = Filters { tags: vec!["horror".into()], kinds: vec![Kind::Nwjs], ..Default::default() };
        let dynamic = create_collection(&core, "Horror", Vec::new(), Some(filter.clone())).unwrap();
        set_in_collection(&core, &picked, "b", true).unwrap();
        set_in_collection(&core, &picked, "a", false).unwrap();
        rename_collection(&core, &dynamic, "Scary").unwrap();
        assert!(create_collection(&core, "  ", Vec::new(), None).is_err());
        drop(core);
        let collections = Aperto::open(dir.path()).unwrap().library().collections;
        assert_eq!(collections.len(), 2);
        assert_eq!(
            (collections[0].name.as_str(), collections[0].games.as_slice()),
            ("Weekend", ["b".to_string()].as_slice())
        );
        assert_eq!((collections[1].name.as_str(), collections[1].filter.as_ref()), ("Scary", Some(&filter)));
    }
}
