//! The single owner of store sign-in state (PLAN "State ownership").
//!
//! Each store has one [`AccountState`], derived from its credential and checked on startup,
//! after sign-in and sign-out, and whenever a store request is refused (401/403, invalid key,
//! failed refresh). library.json's `*User` names are only read once, for migration.
//!
//! Credentials live in the macOS Keychain (service `Aperto`, account = store wire name). With any
//! other data folder than the real one (`APERTO_DATA_DIR`, test temp folders) they live in
//! `<data>/dev-credentials/<store>` instead, so development never touches the user's Keychain.
//!
//! What each store keeps as its credential:
//! - itch.io: the API key. GOG: the refresh token.
//! - Steam, DLsite: the sign-in web view's cookies, a [`CookieJar`] as JSON.
//! - Epic: Legendary's own config in `<data>/legendary` (no Keychain item).

use crate::Aperto;
use crate::error::{Context, Result};
use crate::model::StoreSite;
use crate::task::Notifier;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Keychain service name for every Aperto credential.
pub const KEYCHAIN_SERVICE: &str = "Aperto";

/// What the UI shows for a store account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountState {
    SignedOut,
    /// Verifying the stored credential.
    Checking,
    SignedIn { name: String },
    /// The store refused the stored credential; the user signs in again.
    Expired { name: String },
}

impl AccountState {
    pub fn name(&self) -> Option<&str> {
        match self {
            AccountState::SignedIn { name } | AccountState::Expired { name } => Some(name),
            _ => None,
        }
    }

    pub fn is_signed_in(&self) -> bool {
        matches!(self, AccountState::SignedIn { .. })
    }
}

/// Account state of every store plus credential storage. Lives in [`Aperto::accounts`].
pub struct Accounts {
    states: Mutex<HashMap<StoreSite, AccountState>>,
    /// `None`: the Keychain. `Some(dir)`: one file per store (development).
    file_store: Option<PathBuf>,
    notifier: Notifier,
}

impl Accounts {
    /// Every store starts `Checking` until [`verify_all`] runs.
    pub fn new(data_dir: &Path, notifier: Notifier) -> Self {
        // Any data folder but the real one (APERTO_DATA_DIR, test temp folders) keeps its
        // credentials beside it, so development and tests never touch the user's Keychain.
        let real = crate::store::home().join("Library/Application Support/Aperto");
        let development = cfg!(test) || data_dir != real;
        Self {
            states: Mutex::new(StoreSite::ALL.into_iter().map(|store| (store, AccountState::Checking)).collect()),
            file_store: development.then(|| data_dir.join("dev-credentials")),
            notifier,
        }
    }

    pub fn state(&self, store: StoreSite) -> AccountState {
        self.states.lock().unwrap().get(&store).cloned().unwrap_or(AccountState::SignedOut)
    }

    /// Every store's state, in store order.
    pub fn all(&self) -> Vec<(StoreSite, AccountState)> {
        StoreSite::ALL.into_iter().map(|store| (store, self.state(store))).collect()
    }

    /// Sets a store's state and tells the app when it changed.
    pub fn set(&self, store: StoreSite, state: AccountState) {
        let changed = self.states.lock().unwrap().insert(store, state.clone()) != Some(state);
        if changed {
            self.notifier.changed();
        }
    }

    /// Marks a signed-in account expired (call when the store refuses the credential).
    pub fn expire(&self, store: StoreSite) {
        if let AccountState::SignedIn { name } = self.state(store) {
            self.set(store, AccountState::Expired { name });
        }
    }

    /// The stored credential, if any.
    pub fn credential(&self, store: StoreSite) -> Result<Option<String>> {
        match &self.file_store {
            Some(dir) => match std::fs::read_to_string(dir.join(store.as_str())) {
                Ok(text) => Ok(Some(text)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error.into()),
            },
            None => match security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, store.as_str()) {
                Ok(bytes) => Ok(Some(String::from_utf8(bytes).context("The Keychain item is not text.")?)),
                Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
                Err(error) => Err(error).context("The Keychain could not be read."),
            },
        }
    }

    /// Stores (`Some`) or deletes (`None`) a store's credential.
    pub fn set_credential(&self, store: StoreSite, secret: Option<&str>) -> Result<()> {
        match (&self.file_store, secret) {
            (Some(dir), Some(secret)) => {
                std::fs::create_dir_all(dir)?;
                crate::store::atomic_write(&dir.join(store.as_str()), secret.as_bytes(), 0o600, None)
            }
            (Some(dir), None) => match std::fs::remove_file(dir.join(store.as_str())) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            },
            (None, Some(secret)) => {
                security_framework::passwords::set_generic_password(KEYCHAIN_SERVICE, store.as_str(), secret.as_bytes())
                    .context("The Keychain is not available to keep the key safe.")
            }
            (None, None) => match security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, store.as_str()) {
                Err(error) if error.code() != ERR_SEC_ITEM_NOT_FOUND => {
                    Err(error).context("The Keychain could not be changed.")
                }
                _ => Ok(()),
            },
        }
    }

    /// The stored cookie jar of a web sign-in store (Steam, DLsite, Epic web), if any.
    pub fn cookies(&self, store: StoreSite) -> Result<Option<CookieJar>> {
        self.credential(store)?.map(|text| Ok(serde_json::from_str(&text)?)).transpose()
    }

    pub fn set_cookies(&self, store: StoreSite, jar: Option<&CookieJar>) -> Result<()> {
        let text = jar.map(serde_json::to_string).transpose()?;
        self.set_credential(store, text.as_deref())
    }
}

/// `errSecItemNotFound`.
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

/// One cookie captured from the sign-in web view.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Leading dot: also sent to subdomains.
    pub domain: String,
    pub path: String,
    /// Unix seconds; `None` for a session cookie.
    #[serde(default)]
    pub expires: Option<i64>,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
}

/// The cookies of one store's web session, stored as that store's credential.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieJar(pub Vec<Cookie>);

impl CookieJar {
    /// Unexpired cookies that a browser would send to `url`.
    pub fn matching(&self, url: &str) -> Vec<&Cookie> {
        let Ok(url) = url::Url::parse(url) else { return vec![] };
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let now = chrono::Utc::now().timestamp();
        self.0
            .iter()
            .filter(|cookie| {
                let domain = cookie.domain.trim_start_matches('.').to_ascii_lowercase();
                let domain_ok = host == domain || host.ends_with(&format!(".{domain}"));
                let path = if cookie.path.is_empty() { "/" } else { cookie.path.as_str() };
                domain_ok
                    && url.path().starts_with(path)
                    && (!cookie.secure || url.scheme() == "https")
                    && cookie.expires.is_none_or(|expires| expires > now)
            })
            .collect()
    }

    /// The `Cookie:` header value for `url`, or `None` when no cookie applies.
    pub fn header(&self, url: &str) -> Option<String> {
        let cookies = self.matching(url);
        (!cookies.is_empty()).then(|| {
            cookies.iter().map(|cookie| format!("{}={}", cookie.name, cookie.value)).collect::<Vec<_>>().join("; ")
        })
    }

    /// A cookie's value as sent to `url`.
    pub fn get(&self, name: &str, url: &str) -> Option<&str> {
        self.matching(url).into_iter().find(|cookie| cookie.name == name).map(|cookie| cookie.value.as_str())
    }
}

/// How the sign-in web view knows the user finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInDone {
    /// A navigation or server redirect to a URL starting with this prefix (cancelled, then the
    /// window closes and core gets that URL).
    Redirect(&'static str),
    /// Ask core every 1.5 s with the current cookies ([`poll_signed_in`]).
    Poll,
}

/// What the app's sign-in window (platform/webview.rs) opens for a store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignInPage {
    pub url: String,
    pub done: SignInDone,
    /// Epic only gives its code to a browser that says it is the launcher.
    pub user_agent: Option<&'static str>,
    /// Persistent WKWebsiteDataStore identifier for this store (cleared on sign-out).
    pub data_store: &'static str,
}

/// What the sign-in window hands back when it finishes (not when the user closes it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignInResult {
    /// The redirect URL, or the page URL when polling found the session signed in.
    pub url: String,
    pub cookies: CookieJar,
}

pub const GOG_CLIENT_ID: &str = "46899977096215655";
pub const GOG_REDIRECT: &str = "https://embed.gog.com/on_login_success?origin=client";

/// The web page each store signs in on; `None` for itch.io, which takes a pasted API key.
pub fn sign_in_page(store: StoreSite) -> Option<SignInPage> {
    Some(match store {
        StoreSite::Steam => SignInPage {
            url: "https://store.steampowered.com/login/?redir=account%2F".into(),
            done: SignInDone::Redirect("https://store.steampowered.com/account"),
            user_agent: None,
            data_store: "steam-store",
        },
        StoreSite::Epic => SignInPage {
            url: "https://www.epicgames.com/id/login?responseType=code".into(),
            done: SignInDone::Redirect("https://localhost/launcher/authorized"),
            user_agent: Some("Mozilla/5.0 (Windows NT 10.0; Win64; x64) EpicGamesLauncher"),
            data_store: "epic",
        },
        StoreSite::Gog => SignInPage {
            url: format!(
                "https://auth.gog.com/auth?client_id={GOG_CLIENT_ID}&redirect_uri={}&response_type=code&layout=client2",
                percent_encoding::utf8_percent_encode(GOG_REDIRECT, percent_encoding::NON_ALPHANUMERIC)
            ),
            done: SignInDone::Redirect(GOG_REDIRECT),
            user_agent: None,
            data_store: "gog",
        },
        StoreSite::Dlsite => SignInPage {
            url: "https://play.dlsite.com/login/".into(),
            done: SignInDone::Poll,
            user_agent: None,
            data_store: "dlsite",
        },
        StoreSite::Itch => return None,
    })
}

/// Checks one store's stored credential with the store and sets its state. Network errors keep
/// the account signed in (never report "signed out" for an outage). Owner: stores-a.
pub fn verify(core: &Aperto, store: StoreSite) -> Result<()> {
    let _ = (core, store);
    todo!("stores-a: dispatch to stores::<store>::verify and set the state")
}

/// Startup: imports Electron secrets once (see [`import_electron_secrets`]), then verifies every
/// store. Runs in the background. STARTUP PATH: until stores-a implements it, this only marks
/// every store signed out so the app runs.
pub fn verify_all(core: &Aperto) -> Result<()> {
    for store in StoreSite::ALL {
        core.accounts.set(store, AccountState::SignedOut);
    }
    Ok(())
}

/// Finishes a web sign-in: proves the account with the store, stores the credential, sets the
/// state, and drops the store's cached owned list. Owner: stores-a (dispatch), per-store logic in
/// each store module.
pub fn finish_sign_in(core: &Aperto, store: StoreSite, result: SignInResult) -> Result<()> {
    let _ = (core, store, result);
    todo!("stores-a")
}

/// DLsite's poll: whether these cookies are signed in.
pub fn poll_signed_in(store: StoreSite, cookies: &CookieJar) -> bool {
    let _ = (store, cookies);
    todo!("stores-a: StoreSite::Dlsite => stores::dlsite::signed_in")
}

/// Signs out: deletes the credential (Epic: `legendary auth --delete`), sets `SignedOut`, drops
/// the cached owned list. The app then clears the store's web data store. Owner: stores-a.
pub fn sign_out(core: &Aperto, store: StoreSite) -> Result<()> {
    let _ = (core, store);
    todo!("stores-a")
}

/// One-time import of Electron's `secrets/itch.bin` and `secrets/gog.bin` (Chromium safeStorage:
/// "v10" prefix, AES-128-CBC, key = PBKDF2-SHA1(Keychain "Aperto Safe Storage", "saltysalt",
/// 1003, 16), IV = 16 spaces) into the credential store. Undecryptable: skipped (signed out).
/// Never deletes the Electron files. Owner: stores-a.
pub fn import_electron_secrets(core: &Aperto) -> Result<()> {
    let _ = core;
    todo!("stores-a")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_only_cookies_for_the_host_path_and_scheme() {
        let cookie = |name: &str, domain: &str, path: &str, secure: bool| Cookie {
            name: name.into(),
            value: "v".into(),
            domain: domain.into(),
            path: path.into(),
            secure,
            ..Cookie::default()
        };
        let jar = CookieJar(vec![
            cookie("a", ".dlsite.com", "/", true),
            cookie("b", "play.dlsite.com", "/api", false),
            cookie("c", "store.steampowered.com", "/", false),
        ]);
        assert_eq!(jar.header("https://play.dlsite.com/api/v3/content/sales?last=0").as_deref(), Some("a=v; b=v"));
        assert_eq!(jar.header("http://www.dlsite.com/").as_deref(), None);
        assert_eq!(jar.get("c", "https://store.steampowered.com/account"), Some("v"));
    }

    #[test]
    fn credentials_stay_in_the_data_folder_during_development() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = Accounts {
            states: Mutex::new(HashMap::new()),
            file_store: Some(dir.path().join("dev-credentials")),
            notifier: Notifier::default(),
        };
        assert_eq!(accounts.credential(StoreSite::Itch).unwrap(), None);
        accounts.set_credential(StoreSite::Itch, Some("key")).unwrap();
        assert_eq!(accounts.credential(StoreSite::Itch).unwrap().as_deref(), Some("key"));
        accounts.set_credential(StoreSite::Itch, None).unwrap();
        accounts.set_credential(StoreSite::Itch, None).unwrap();
        assert_eq!(accounts.credential(StoreSite::Itch).unwrap(), None);
    }
}
