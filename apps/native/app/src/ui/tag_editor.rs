//! TagEditor: one-line tag field with a search-or-add popover (spec: ui-main.md §4.5,
//! ui-settings.md §4). Used by the game page and the tag manager's "Blocked" field.
//! Owner: ui-main. PLACEHOLDER.

use gpui_kit::{prelude::*, *};

/// Emitted with the new tag list whenever the user adds or removes a tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagsChanged(pub Vec<String>);

pub struct TagEditor {
    pub tags: Vec<String>,
    pub placeholder: SharedString,
}

impl EventEmitter<TagsChanged> for TagEditor {}

impl TagEditor {
    pub fn new(tags: Vec<String>, placeholder: impl Into<SharedString>, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { tags, placeholder: placeholder.into() }
    }

    /// Replaces the tags shown (saved tags changed elsewhere).
    pub fn set_tags(&mut self, tags: Vec<String>, cx: &mut Context<Self>) {
        self.tags = tags;
        cx.notify();
    }
}

impl Render for TagEditor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(if self.tags.is_empty() { self.placeholder.to_string() } else { self.tags.join(", ") })
    }
}
