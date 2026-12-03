//! CrossOver ratings from CodeWeavers' compatibility search (spec: windows.md §13). Owner: windows.

use crate::Aperto;
use crate::error::{Result, bail};
use crate::model::title_matches;
use regex::Regex;
use std::collections::HashMap;
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::Duration;

const SITE: &str = "https://www.codeweavers.com";

/// How well CrossOver runs a game, out of five stars.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrossoverRating {
    pub title: String,
    pub url: String,
    pub stars: u8,
}

/// Ratings looked up this session, by name (failures are not kept), in [`Aperto::ratings`].
#[derive(Debug, Default)]
pub struct Ratings {
    pub cache: Mutex<HashMap<String, Option<CrossoverRating>>>,
    /// A store's whole list asks at once, so CodeWeavers gets two searches at a time, in order.
    slots: Mutex<Slots>,
    turn: Condvar,
}

#[derive(Debug, Default)]
struct Slots {
    searching: usize,
    issued: u64,
    admitted: u64,
}

impl Ratings {
    /// Waits for one of the two search slots, first come first served.
    fn queued<T>(&self, work: impl FnOnce() -> T) -> T {
        let mut slots = self.slots.lock().unwrap();
        let ticket = slots.issued;
        slots.issued += 1;
        while slots.admitted != ticket || slots.searching >= 2 {
            slots = self.turn.wait(slots).unwrap();
        }
        slots.admitted += 1;
        slots.searching += 1;
        drop(slots);
        self.turn.notify_all();
        let result = work();
        self.slots.lock().unwrap().searching -= 1;
        self.turn.notify_all();
        result
    }
}

/// The rating for a game name; at most 2 searches at a time.
pub fn rating(core: &Aperto, name: &str) -> Result<Option<CrossoverRating>> {
    if let Some(known) = core.ratings.cache.lock().unwrap().get(name) {
        return Ok(known.clone());
    }
    let page = core.ratings.queued(|| -> Result<String> {
        let url = format!("{SITE}/compatibility?name={}&search=app", encode_component(name));
        let mut response = crate::net::agent(Duration::from_secs(20)).get(&url).call()?;
        let status = response.status();
        if !status.is_success() {
            bail!("CodeWeavers answered {}.", status.as_u16());
        }
        Ok(response.body_mut().read_to_string()?)
    })?;
    let rating = parse_ratings(&page, name);
    core.ratings.cache.lock().unwrap().insert(name.to_string(), rating.clone());
    Ok(rating)
}

/// JavaScript `encodeURIComponent`.
fn encode_component(text: &str) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    utf8_percent_encode(text, COMPONENT).to_string()
}

/// Each app on the search page, with its Mac rating out of five stars.
fn parse_all(html: &str) -> Vec<CrossoverRating> {
    static ROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?s)<tr id="key_[0-9]+">(.*?)</tr>"#).unwrap());
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"href="(/compatibility/crossover/[^"]+)">([^<]+)</a>"#).unwrap());
    static STARS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?s)<ul class="star-rating-table">(.*?)</ul>"#).unwrap());
    ROW.captures_iter(html)
        .filter_map(|row| {
            let row = &row[1];
            let link = LINK.captures(row)?;
            let stars = STARS.captures(row)?;
            Some(CrossoverRating {
                title: decode(link[2].trim()),
                url: format!("{SITE}{}", &link[1]),
                stars: stars[1].matches(r#"class="active""#).count().min(u8::MAX as usize) as u8,
            })
        })
        .collect()
}

fn decode(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// Picks the rating for `name` from a search results page.
pub fn parse_ratings(html: &str, name: &str) -> Option<CrossoverRating> {
    let letters = |text: &str| text.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let rated: Vec<_> = parse_all(html).into_iter().filter(|rating| rating.stars > 0).collect();
    let same = rated.iter().find(|rating| letters(&rating.title) == letters(name));
    same.or_else(|| rated.iter().find(|rating| title_matches(name, &rating.title))).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u32, slug: &str, title: &str, stars: usize) -> String {
        let star = |n| {
            if n <= stars {
                r#"<li class="active"><i class="fa-solid fa-star"></i></li>"#
            } else {
                r#"<li><i class="fa-regular fa-star"></i></li>"#
            }
        };
        format!(
            "<tr id=\"key_{id}\">\n<td style=\"width:50%\"><a href=\"/compatibility/crossover/{slug}\">{title}</a></td>\n<td>The Creative Assembly</td>\n<td><ul class=\"star-rating-table\">{}</ul></td>\n</tr>",
            (1..=5).map(star).collect::<String>()
        )
    }

    #[test]
    fn reads_each_apps_title_page_and_stars_from_the_search_page() {
        let page = format!(
            "<table><tbody>{}{}{}</tbody></table>",
            row(13198, "alien-isolation", "Alien: Isolation", 4),
            row(1, "borderlands-4", "Borderlands &amp; Co", 2),
            row(2, "unrated", "Unrated Game", 0),
        );
        assert_eq!(
            parse_ratings(&page, "Alien Isolation"),
            Some(CrossoverRating {
                title: "Alien: Isolation".into(),
                url: "https://www.codeweavers.com/compatibility/crossover/alien-isolation".into(),
                stars: 4,
            })
        );
        let decoded = parse_ratings(&page, "Borderlands & Co").unwrap();
        assert_eq!((decoded.title.as_str(), decoded.stars), ("Borderlands & Co", 2));
        // Unrated entries are no rating at all.
        assert_eq!(parse_ratings(&page, "Unrated Game"), None);
    }
}
