//! Every F95zone request lives here (PLAN: isolated and swappable; spec: f95-press.md Part 1,
//! metadata.md §4). Owner: stores-b. As a guest only `checker.php` (versions) and thread pages
//! (title, tags) work, so there is no search: only games already linked to a thread are checked.
//! Failures come back as errors so callers never mistake them for "nothing new".

use crate::error::{Result, anyhow, bail};
use crate::model::normalize_tags;
use crate::net;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

const UNREACHABLE: &str = "F95zone could not be reached. Try again.";

/// What a thread page says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Thread {
    /// Game name from the `h1`, without the prefix labels and `[version] [developer]`.
    pub title: String,
    /// Normalized tags.
    pub tags: Vec<String>,
}

/// Latest version per thread id from `/sam/checker.php` (100 ids per request, the most it
/// takes). Ids F95zone does not know are left out; any failed request fails the whole check.
pub fn versions(ids: &[String]) -> Result<HashMap<String, String>> {
    let mut seen = HashSet::new();
    let ids: Vec<&str> = ids.iter().map(String::as_str).filter(|id| is_thread_id(id) && seen.insert(*id)).collect();
    let mut found = HashMap::new();
    for batch in ids.chunks(100) {
        let url = format!("https://f95zone.to/sam/checker.php?threads={}", batch.join(","));
        let body = net::agent(Duration::from_secs(20))
            .get(&url)
            .call()
            .ok()
            .and_then(|mut response| response.body_mut().read_to_string().ok())
            .ok_or_else(|| anyhow!(UNREACHABLE))?;
        found.extend(parse_versions(&body)?);
    }
    Ok(found)
}

/// Parses one checker.php answer: `{"status":"ok","msg":{"<id>":"<version>"}}`, or "Thread not
/// found" when it knows none of the ids. Anything else (a login or bot page, a 400) is an error.
pub fn parse_versions(json: &str) -> Result<HashMap<String, String>> {
    let body: Value = serde_json::from_str(json).map_err(|_| anyhow!(UNREACHABLE))?;
    match (body["status"].as_str(), &body["msg"]) {
        (Some("ok"), Value::Object(versions)) => {
            Ok(versions.iter().filter_map(|(id, version)| Some((id.clone(), version.as_str()?.to_string()))).collect())
        }
        (Some("error"), message) if message == "Thread not found" => Ok(HashMap::new()),
        _ => bail!(UNREACHABLE),
    }
}

/// A thread's title and tags. Requests are spaced a second apart, so Find tags and Re-add tags
/// over many F95 games do not hammer the site.
pub fn thread(id: &str) -> Result<Thread> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !is_thread_id(id) {
        bail!("Invalid game reference.");
    }
    {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(wait) = last.and_then(|at| Duration::from_secs(1).checked_sub(at.elapsed())) {
            std::thread::sleep(wait);
        }
        *last = Some(Instant::now());
    }
    let mut response = net::agent(Duration::from_secs(20))
        .get(format!("https://f95zone.to/threads/{id}/"))
        .call()
        .map_err(|_| anyhow!(UNREACHABLE))?;
    if !response.status().is_success() {
        bail!(UNREACHABLE);
    }
    let html = response.body_mut().read_to_string().map_err(|_| anyhow!(UNREACHABLE))?;
    Ok(parse_thread(&html))
}

/// Parses a thread page.
pub fn parse_thread(html: &str) -> Thread {
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"<a href="/tags/[^"]+"[^>]*class="tagItem[^"]*"[^>]*>\s*([^<]+?)\s*</a>"#).unwrap()
    });
    static H1: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r#"(?s)<h1 class="p-title-value">(.*?)</h1>"#).unwrap());
    static MARKUP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<[^>]*>").unwrap());
    static BRACKETS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(\s*\[[^\]]*\])+\s*$").unwrap());
    let tags: Vec<String> = TAG.captures_iter(html).map(|captures| decode(&captures[1])).collect();
    // The h1 holds the prefix labels (engine, status) in spans, then `Name [version] [developer]`.
    let title = H1
        .captures(html)
        .map(|captures| {
            let text = captures[1].rsplit("</span>").next().unwrap_or_default();
            let text = decode(&MARKUP.replace_all(text, ""));
            BRACKETS.replace(&text, "").trim().to_string()
        })
        .unwrap_or_default();
    Thread { title, tags: normalize_tags(&tags) }
}

fn is_thread_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn decode(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_checker_versions_and_tells_failures_apart_from_unknown_threads() {
        let versions = parse_versions(r#"{"status":"ok","msg":{"2":"v1.2.4","326078":"Final"}}"#).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions["2"], "v1.2.4");
        assert!(parse_versions(r#"{"status":"error","msg":"Thread not found"}"#).unwrap().is_empty());
        assert!(parse_versions(r#"{"status":"error","msg":"Invalid threads data or >100"}"#).is_err());
        assert!(
            parse_versions(r#"{"status":"error","msg":"You have to be logged in to see Latest Updates."}"#).is_err()
        );
        assert!(parse_versions("<!DOCTYPE html><title>Just a moment...</title>").is_err());
    }

    #[test]
    fn reads_the_name_and_tags_from_a_thread_page() {
        let html = r#"<h1 class="p-title-value"><span class="p-title-prefix"><a href="/forums/games.2/?prefix_id=2" class="labelLink" rel="nofollow"><span class="label label--blue" dir="auto">RPGM</span></a><span class="label-append">&nbsp;</span><a href="/forums/games.2/?prefix_id=18" class="labelLink" rel="nofollow"><span class="label label--blue" dir="auto">Completed</span></a><span class="label-append">&nbsp;</span></span>Noxian Nights &amp; Days [v1.2.4] [Hreinn Games]</h1>
            <span class="js-tagList">
                <a href="/tags/2d-game/" class="tagItem tagItem--tag_2d-game" dir="auto">
                    2d game
                </a>
                <a href="/tags/point-click/" class="tagItem tagItem--tag_point-click" dir="auto">
                    Point &amp; Click
                </a>
            </span>"#;
        assert_eq!(
            parse_thread(html),
            Thread { title: "Noxian Nights & Days".into(), tags: vec!["2d game".into(), "point & click".into()] }
        );
    }
}
