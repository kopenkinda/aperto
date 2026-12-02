//! Library-wide tag edits (spec: metadata.md §6). Owner: meta. Per-game tags:
//! `library::set_tags`.

use crate::Aperto;
use crate::error::Result;
use crate::model::TagColor;

/// Renames (or merges) a tag on every game; "Enter a tag name of at most 40 characters."
pub fn rename_tag(core: &Aperto, from: &str, to: &str) -> Result<()> {
    let _ = (core, from, to);
    todo!("meta")
}

/// Removes a tag from every game and its color.
pub fn delete_tag(core: &Aperto, tag: &str) -> Result<()> {
    let _ = (core, tag);
    todo!("meta")
}

/// Replaces the blocked list and removes those tags (and colors) everywhere.
pub fn set_blocked_tags(core: &Aperto, tags: &[String]) -> Result<()> {
    let _ = (core, tags);
    todo!("meta")
}

pub fn set_tag_color(core: &Aperto, tag: &str, color: Option<TagColor>) -> Result<()> {
    let _ = (core, tag, color);
    todo!("meta")
}
