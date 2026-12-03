//! Library-wide tag edits (spec: metadata.md §6). Owner: meta. Per-game tags:
//! `library::set_tags`.

use crate::Aperto;
use crate::error::{Result, bail};
use crate::model::{TagColor, allowed_tags, normalize_tags};

/// Renames (or merges) a tag on every game; "Enter a tag name of at most 40 characters."
pub fn rename_tag(core: &Aperto, from: &str, to: &str) -> Result<()> {
    let Some(to) = normalize_tags(&[to]).into_iter().next().filter(|to| to.encode_utf16().count() <= 40) else {
        bail!("Enter a tag name of at most 40 characters.");
    };
    if from == to {
        return Ok(());
    }
    core.store.update(|library| {
        for index in 0..library.games.len() {
            let game = &library.games[index];
            if !game.tags.iter().any(|tag| tag == from) {
                continue;
            }
            let renamed: Vec<&str> = game.tags.iter().map(|tag| if tag == from { to.as_str() } else { tag }).collect();
            library.games[index].tags = allowed_tags(library, &renamed);
        }
        let blocked = library.blocked().contains(&to);
        let colors = library.tag_colors.get_or_insert_default();
        // A merged tag keeps the color it already had; a blocked one has none.
        if let Some(color) = colors.shift_remove(from)
            && !colors.contains_key(&to)
            && !blocked
        {
            colors.insert(to.clone(), color);
        }
        Ok(())
    })
}

/// Removes a tag from every game and its color.
pub fn delete_tag(core: &Aperto, tag: &str) -> Result<()> {
    core.store.update(|library| {
        for game in &mut library.games {
            game.tags.retain(|item| item != tag);
        }
        library.tag_colors.get_or_insert_default().shift_remove(tag);
        Ok(())
    })
}

/// Replaces the blocked list and removes those tags (and colors) everywhere.
pub fn set_blocked_tags(core: &Aperto, tags: &[String]) -> Result<()> {
    let blocked = normalize_tags(tags);
    core.store.update(|library| {
        for game in &mut library.games {
            game.tags.retain(|tag| !blocked.contains(tag));
        }
        library.tag_colors.get_or_insert_default().retain(|tag, _| !blocked.contains(tag));
        library.blocked_tags = Some(blocked);
        Ok(())
    })
}

pub fn set_tag_color(core: &Aperto, tag: &str, color: Option<TagColor>) -> Result<()> {
    core.store.update(|library| {
        let colors = library.tag_colors.get_or_insert_default();
        colors.shift_remove(tag);
        if let Some(color) = color {
            colors.insert(tag.to_string(), color);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{self, Game};

    #[test]
    fn renames_merges_colors_and_deletes_tags_across_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        core.store
            .update(|library| {
                library.games.push(Game {
                    id: "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10".into(),
                    name: "The Quiet Valley".into(),
                    tags: vec!["horror".into(), "rpg".into(), "spooky".into()],
                    added_at: model::now_iso(),
                    ..Game::default()
                });
                Ok(())
            })
            .unwrap();
        let tags = || core.library().games[0].tags.clone();
        set_tag_color(&core, "spooky", Some(TagColor::Violet)).unwrap();
        // Merging into an existing tag leaves one copy and carries the color over.
        rename_tag(&core, "spooky", " Horror ").unwrap();
        assert_eq!(tags(), ["horror", "rpg"]);
        assert_eq!(core.library().tag_color("horror"), Some(TagColor::Violet));
        assert_eq!(core.library().tag_color("spooky"), None);
        rename_tag(&core, "rpg", "RPG Maker").unwrap();
        assert_eq!(tags(), ["horror", "rpg maker"]);
        let error = rename_tag(&core, "horror", &"x".repeat(41)).unwrap_err();
        assert_eq!(error.to_string(), "Enter a tag name of at most 40 characters.");
        delete_tag(&core, "horror").unwrap();
        assert_eq!(tags(), ["rpg maker"]);
        assert!(core.library().tag_colors.unwrap().is_empty());
    }
}
