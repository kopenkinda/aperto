//! Shared HTTP and download helpers (spec: stores.md §4.7, launch.md §4.0). Owner: stores-a.
//! All HTTP goes through `ureq` (rustls). Every request sends [`USER_AGENT`] unless a store
//! needs its own.

use crate::accounts::{Cookie, CookieJar};
use crate::error::{Context, Result, anyhow, bail};
use crate::task::Cancel;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

/// Browser-like UA the Electron app sends (F95 and DLsite show bot pages without it).
pub const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Apple Silicon Mac OS X) Aperto";

/// An agent with this overall timeout, the UA set, and non-2xx answers returned (not errors).
pub fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .build()
        .into()
}

/// GET a pinned file: "The <label> could not be downloaded. Try again." / "The downloaded <label>
/// did not match the expected file."
pub fn fetch_pinned(url: &str, sha256: &str, label: &str, timeout: Duration) -> Result<Vec<u8>> {
    let failed = || format!("The {label} could not be downloaded. Try again.");
    let mut response = agent(timeout).get(url).call().with_context(failed)?;
    if !response.status().is_success() {
        bail!(failed());
    }
    let data = response.body_mut().with_config().limit(u64::MAX).read_to_vec().with_context(failed)?;
    if crate::store::sha256_hex(&data) != sha256 {
        bail!("The downloaded {label} did not match the expected file.");
    }
    Ok(data)
}

/// Returns `<folder>/.installed` if present; else builds into `<folder>.<uuid>.partial`, writes
/// the marker (`build`'s record), and renames it into place. Concurrent calls for one folder
/// share one build. An interrupted download never looks installed.
pub fn install_once(folder: &Path, build: impl FnOnce(&Path) -> Result<String>) -> Result<String> {
    static BUILDS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Default::default);
    let turn = BUILDS.lock().unwrap().entry(folder.to_path_buf()).or_default().clone();
    // A caller that waited here finds the marker the first build wrote.
    let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
    if let Ok(record) = fs::read_to_string(folder.join(".installed")) {
        return Ok(record);
    }
    let mut partial = folder.as_os_str().to_owned();
    partial.push(format!(".{}.partial", uuid::Uuid::new_v4()));
    let partial = PathBuf::from(partial);
    let result = (|| {
        if let Some(parent) = folder.parent() {
            fs::create_dir_all(parent)?;
        }
        let record = build(&partial)?;
        fs::create_dir_all(&partial)?;
        fs::write(partial.join(".installed"), &record)?;
        match fs::remove_dir_all(folder) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        fs::rename(&partial, folder)?;
        Ok(record)
    })();
    let _ = fs::remove_dir_all(&partial);
    result
}

/// Streams a GET to `file` (exclusive create, 0600), reporting bytes received and the total
/// when known; checks `cancel` between chunks. Returns the byte count. A failed or stopped
/// download leaves no file behind.
pub fn download_to(
    request: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    file: &Path,
    cancel: &Cancel,
    on_bytes: &dyn Fn(u64, Option<u64>),
) -> Result<u64> {
    cancel.check()?;
    let response = request.call()?;
    if !response.status().is_success() {
        bail!("The server answered HTTP {}.", response.status().as_u16());
    }
    let total = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
        .filter(|total| *total > 0);
    let mut output = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?;
    let result = (|| {
        let mut reader = response.into_body().into_with_config().limit(u64::MAX).reader();
        let mut buffer = vec![0; 256 * 1024];
        let mut received = 0;
        loop {
            cancel.check()?;
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read])?;
            received += read as u64;
            on_bytes(received, total);
        }
        output.sync_all()?;
        Ok(received)
    })();
    if result.is_err() {
        let _ = fs::remove_file(file);
    }
    result
}

/// What a [`session_get`] ended on.
#[derive(Debug)]
pub struct SessionResponse {
    pub status: u16,
    /// The URL after redirects.
    pub url: String,
    pub body: String,
}

/// GET with a browser session's cookies, as Electron's `session.fetch` does: redirects are
/// followed by hand so every hop sends the cookies that apply to it, and cookies the store sets
/// (a refreshed sign-in, for one) go into `jar`. The caller saves `jar` when it changed.
pub fn session_get(jar: &mut CookieJar, url: &str, timeout: Duration) -> Result<SessionResponse> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent(USER_AGENT)
        .build()
        .into();
    let mut url = url::Url::parse(url)?;
    for _ in 0..10 {
        let mut request = agent.get(url.as_str());
        if let Some(cookies) = jar.header(url.as_str()) {
            request = request.header("Cookie", cookies);
        }
        let mut response = request.call()?;
        for header in response.headers().get_all("set-cookie") {
            if let Ok(header) = header.to_str() {
                set_cookie(jar, &url, header, chrono::Utc::now().timestamp());
            }
        }
        let location = response.headers().get("location").and_then(|value| value.to_str().ok());
        if response.status().is_redirection()
            && let Some(location) = location
        {
            url = url.join(location)?;
            continue;
        }
        let body = response.body_mut().read_to_string().unwrap_or_default();
        return Ok(SessionResponse { status: response.status().as_u16(), url: url.into(), body });
    }
    Err(anyhow!("Too many redirects from {url}"))
}

/// Applies one `Set-Cookie` header received from `url` to the jar (RFC 6265, the parts stores use).
pub(crate) fn set_cookie(jar: &mut CookieJar, url: &url::Url, header: &str, now: i64) {
    let mut parts = header.split(';');
    let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else { return };
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let default_path = match url.path().rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(end) => url.path()[..end].to_string(),
    };
    let mut cookie = Cookie {
        name: name.trim().into(),
        value: value.trim().into(),
        domain: host.clone(),
        path: default_path,
        ..Cookie::default()
    };
    let mut max_age = None;
    for attribute in parts {
        let (key, value) = attribute.split_once('=').unwrap_or((attribute, ""));
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "domain" if !value.is_empty() => {
                let domain = value.trim_start_matches('.').to_ascii_lowercase();
                if host != domain && !host.ends_with(&format!(".{domain}")) {
                    return;
                }
                cookie.domain = format!(".{domain}");
            }
            "path" if value.starts_with('/') => cookie.path = value.into(),
            "max-age" => max_age = value.parse::<i64>().ok(),
            "expires" => {
                // Some servers write the date with dashes ("01-Jan-2030").
                let date = value.replace('-', " ");
                if let Ok(date) = chrono::DateTime::parse_from_rfc2822(&date) {
                    cookie.expires = Some(date.timestamp());
                }
            }
            "secure" => cookie.secure = true,
            "httponly" => cookie.http_only = true,
            _ => {}
        }
    }
    if let Some(seconds) = max_age {
        cookie.expires = Some(now.saturating_add(seconds));
    }
    jar.0.retain(|old| !(old.name == cookie.name && old.domain == cookie.domain && old.path == cookie.path));
    if cookie.expires.is_none_or(|expires| expires > now) {
        jar.0.push(cookie);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interrupted_build_never_looks_installed() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("tool/1.0");
        let error = install_once(&folder, |partial| {
            fs::create_dir_all(partial)?;
            fs::write(partial.join("half"), "x")?;
            bail!("The tool could not be downloaded. Try again.")
        });
        assert!(error.is_err());
        assert!(!folder.exists());
        assert_eq!(fs::read_dir(dir.path().join("tool")).map(|entries| entries.count()).unwrap_or(0), 0);

        let record = install_once(&folder, |partial| {
            fs::create_dir_all(partial)?;
            fs::write(partial.join("tool"), "x")?;
            Ok("record".into())
        });
        assert_eq!(record.unwrap(), "record");
        assert!(folder.join("tool").exists());
        // Installed once: the build does not run again.
        assert_eq!(install_once(&folder, |_| panic!("built twice")).unwrap(), "record");
    }

    #[test]
    fn cookies_a_store_sets_replace_old_ones_and_expire() {
        let url = url::Url::parse("https://login.steampowered.com/jwt/refresh").unwrap();
        let mut jar = CookieJar::default();
        set_cookie(&mut jar, &url, "steamLoginSecure=old; Domain=steampowered.com; Path=/; Secure; HttpOnly", 0);
        set_cookie(&mut jar, &url, "steamLoginSecure=new; Domain=.steampowered.com; Path=/; Secure", 0);
        set_cookie(&mut jar, &url, "other=x; Domain=example.com", 0);
        assert_eq!(jar.get("steamLoginSecure", "https://store.steampowered.com/account"), Some("new"));
        assert_eq!(jar.0.len(), 1);
        set_cookie(&mut jar, &url, "steamLoginSecure=; Domain=steampowered.com; Path=/; Max-Age=0", 0);
        assert!(jar.0.is_empty());
    }
}
