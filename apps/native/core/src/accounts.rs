//! The single owner of store sign-in state (PLAN "State ownership").
//!
//! Each store has one [`AccountState`], derived from its credential and checked on startup,
//! after sign-in and sign-out, and whenever a store request is refused (401/403, invalid key,
//! failed refresh). library.json's `*User` names are only read once, for migration.
//!
//! Credentials live in `<data>/credentials/<store>`, readable only by the user (mode 0600), like
//! Legendary's Epic sign-in. Not the Keychain: a self-signed build has no Apple Team ID, so the
//! Keychain trusts each build by its hash and asks for the password after every update. Items an
//! earlier build kept in the Keychain (service `Aperto`) move to files once, at startup.
//!
//! What each store keeps as its credential:
//! - itch.io: the API key. GOG: the refresh token.
//! - Steam, DLsite: the sign-in web view's cookies, a [`CookieJar`] as JSON.
//! - Epic: Legendary's own config in `<data>/legendary` (no Keychain item).
//! - F95zone: its OIDC tokens as JSON (`stores::f95`). It signs in in the user's browser
//!   ([`stores::f95::begin_sign_in`]), not in the sign-in window.

use crate::Aperto;
use crate::error::{Context, Result, bail};
use crate::model::StoreSite;
use crate::stores;
use crate::task::Notifier;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Keychain service earlier builds kept credentials under.
pub const KEYCHAIN_SERVICE: &str = "Aperto";

/// What the UI shows for a store account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountState {
    SignedOut,
    /// Verifying the stored credential.
    Checking,
    SignedIn {
        name: String,
    },
    /// The store refused the stored credential; the user signs in again.
    Expired {
        name: String,
    },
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
    /// Each store's state and its generation (see [`Accounts::generation`]).
    states: Mutex<HashMap<StoreSite, (AccountState, u64)>>,
    /// One file per store.
    dir: PathBuf,
    /// The real data folder: earlier builds' Keychain items move from there. Never in development.
    keychain: bool,
    notifier: Notifier,
}

impl Accounts {
    /// Every store starts `Checking` until [`verify_all`] runs.
    pub fn new(data_dir: &Path, notifier: Notifier) -> Self {
        let real = crate::store::home().join("Library/Application Support/Aperto");
        Self {
            states: Mutex::new(
                StoreSite::ACCOUNTS.into_iter().map(|store| (store, (AccountState::Checking, 0))).collect(),
            ),
            dir: data_dir.join("credentials"),
            keychain: !cfg!(test) && data_dir == real,
            notifier,
        }
    }

    pub fn state(&self, store: StoreSite) -> AccountState {
        self.states.lock().unwrap().get(&store).map_or(AccountState::SignedOut, |(state, _)| state.clone())
    }

    /// Counts every [`set`](Self::set) of a store's state. A result read under an older generation
    /// belongs to an account that changed meanwhile, even one that looks the same (every DLsite
    /// account is "your DLsite account").
    pub fn generation(&self, store: StoreSite) -> u64 {
        self.states.lock().unwrap().get(&store).map_or(0, |(_, generation)| *generation)
    }

    /// Every account's state, in display order.
    pub fn all(&self) -> Vec<(StoreSite, AccountState)> {
        StoreSite::ACCOUNTS.into_iter().map(|store| (store, self.state(store))).collect()
    }

    /// Sets a store's state and tells the app when it changed.
    pub fn set(&self, store: StoreSite, state: AccountState) {
        self.set_if(store, None, state);
    }

    /// [`set`](Self::set), unless anything set the state since `generation`; returns whether it did.
    fn set_if(&self, store: StoreSite, generation: Option<u64>, state: AccountState) -> bool {
        let mut states = self.states.lock().unwrap();
        let (current, count) = states.entry(store).or_insert((AccountState::SignedOut, 0));
        if generation.is_some_and(|generation| generation != *count) {
            return false;
        }
        *count += 1;
        let changed = *current != state;
        *current = state;
        drop(states);
        if changed {
            self.notifier.changed();
        }
        true
    }

    /// Marks a signed-in account expired (call when the store refuses the credential).
    pub fn expire(&self, store: StoreSite) {
        self.expire_since(store, self.generation(store));
    }

    /// [`expire`](Self::expire), unless the state changed since `generation`, read when the refused
    /// request started: then the refusal was for an account that is gone.
    pub(crate) fn expire_since(&self, store: StoreSite, generation: u64) {
        if let AccountState::SignedIn { name } = self.state(store) {
            self.set_if(store, Some(generation), AccountState::Expired { name });
        }
    }

    /// The stored credential, if any.
    pub fn credential(&self, store: StoreSite) -> Result<Option<String>> {
        match std::fs::read_to_string(self.dir.join(store.as_str())) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).context("Aperto could not read the sign-in."),
        }
    }

    /// Stores (`Some`) or deletes (`None`) a store's credential.
    pub fn set_credential(&self, store: StoreSite, secret: Option<&str>) -> Result<()> {
        let file = self.dir.join(store.as_str());
        match secret {
            Some(secret) => {
                std::fs::create_dir_all(&self.dir)?;
                std::fs::set_permissions(&self.dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
                crate::store::atomic_write(&file, secret.as_bytes(), 0o600, None)
            }
            None => match std::fs::remove_file(file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            },
        }
    }

    /// Moves the credentials earlier builds kept in the Keychain to files, once. macOS may ask for
    /// the Keychain password one last time; a refusal leaves that store signed out.
    fn move_from_keychain(&self) {
        let done = self.dir.join(".moved-from-keychain");
        if !self.keychain || done.exists() {
            return;
        }
        use security_framework::passwords::{delete_generic_password, get_generic_password};
        for store in StoreSite::ACCOUNTS {
            if !matches!(self.credential(store), Ok(None)) {
                continue;
            }
            match get_generic_password(KEYCHAIN_SERVICE, store.as_str()) {
                Ok(bytes) => match String::from_utf8(bytes).map(|secret| self.set_credential(store, Some(&secret))) {
                    Ok(Ok(())) => {
                        let _ = delete_generic_password(KEYCHAIN_SERVICE, store.as_str());
                    }
                    _ => log::warn!("Could not move the {} sign-in out of the Keychain", store.as_str()),
                },
                Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => {}
                Err(error) => log::warn!("Could not read the {} sign-in from the Keychain: {error}", store.as_str()),
            }
        }
        if std::fs::create_dir_all(&self.dir).is_ok() {
            let _ = std::fs::write(done, "");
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

    /// Saves `jar`, the cookies `read` became while a store refreshed them, unless nothing changed
    /// or a sign-in or sign-out replaced the credential meanwhile.
    pub fn keep_refreshed(&self, store: StoreSite, read: &CookieJar, jar: &CookieJar) -> Result<()> {
        if jar != read && self.cookies(store).ok().flatten().as_ref() == Some(read) {
            self.set_cookies(store, Some(jar))?;
        }
        Ok(())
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

/// The web page each store signs in on; `None` for itch.io, which takes a pasted API key, and
/// F95zone, which signs in in the user's browser.
pub fn sign_in_page(store: StoreSite) -> Option<SignInPage> {
    Some(match store {
        StoreSite::Steam => SignInPage {
            url: "https://store.steampowered.com/login/?redir=account%2F".into(),
            done: SignInDone::Redirect("https://store.steampowered.com/account"),
            user_agent: None,
        },
        StoreSite::Epic => SignInPage {
            url: "https://www.epicgames.com/id/login?responseType=code".into(),
            done: SignInDone::Redirect("https://localhost/launcher/authorized"),
            user_agent: Some("Mozilla/5.0 (Windows NT 10.0; Win64; x64) EpicGamesLauncher"),
        },
        StoreSite::Gog => SignInPage {
            url: format!(
                "https://auth.gog.com/auth?client_id={GOG_CLIENT_ID}&redirect_uri={}&response_type=code&layout=client2",
                percent_encoding::utf8_percent_encode(GOG_REDIRECT, percent_encoding::NON_ALPHANUMERIC)
            ),
            done: SignInDone::Redirect(GOG_REDIRECT),
            user_agent: None,
        },
        StoreSite::Dlsite => {
            SignInPage { url: "https://play.dlsite.com/login/".into(), done: SignInDone::Poll, user_agent: None }
        }
        StoreSite::Itch | StoreSite::F95 => return None,
    })
}

/// Checks one store's stored credential with the store and sets its state. Network errors keep
/// the account signed in (never report "signed out" for an outage). Owner: stores-a.
pub fn verify(core: &Aperto, store: StoreSite) -> Result<()> {
    let generation = core.accounts.generation(store);
    let previous = core.accounts.state(store);
    let checked = match has_credential(core, store) {
        Ok(false) => Ok(AccountState::SignedOut),
        Ok(true) => match store {
            StoreSite::Steam => stores::steam::verify(core),
            StoreSite::Epic => stores::epic::verify(core),
            StoreSite::Gog => stores::gog::verify(core),
            StoreSite::Itch => stores::itch::verify(core),
            StoreSite::Dlsite => stores::dlsite::verify(core),
            StoreSite::F95 => stores::f95::verify(core),
        },
        Err(error) => {
            // An unreadable credential cannot sign anything in; signing in again replaces it.
            log::warn!("The {} credential could not be read: {error:#}", store.as_str());
            Ok(AccountState::SignedOut)
        }
    };
    apply(core, store, generation, settled(store, &previous, checked));
    Ok(())
}

/// Whether a store has a credential at all (Epic: Legendary's signed-in user file).
fn has_credential(core: &Aperto, store: StoreSite) -> Result<bool> {
    Ok(match store {
        StoreSite::Epic => stores::epic::user_file(core).exists(),
        _ => core.accounts.credential(store)?.is_some(),
    })
}

/// The state a check leaves: what the store said, or, when it could not be asked, the last known
/// state (an account with a credential counts as signed in until a store refuses it).
fn settled(store: StoreSite, previous: &AccountState, checked: Result<AccountState>) -> AccountState {
    match checked {
        Ok(state) => state,
        Err(error) => {
            log::warn!("Could not check the {} account: {error:#}", store.as_str());
            match previous {
                AccountState::SignedIn { .. } | AccountState::Expired { .. } => previous.clone(),
                _ => AccountState::SignedIn { name: fallback_name(store) },
            }
        }
    }
}

/// Sets a checked state unless a sign-in, sign-out or refusal changed the state while the check
/// ran (`generation` moved on): that newer state wins over a check of the old credential.
fn apply(core: &Aperto, store: StoreSite, generation: u64, state: AccountState) {
    let signed_in = state.is_signed_in();
    if core.accounts.set_if(store, Some(generation), state) && !signed_in {
        core.stores.forget_owned(store);
    }
}

/// The name shown when the store cannot say who is signed in (Electron's fallback copy).
pub(crate) fn fallback_name(store: StoreSite) -> String {
    let store = match store {
        StoreSite::Epic => "Epic",
        store => store.label(),
    };
    format!("your {store} account")
}

/// Marks an account refused by its store (see [`Accounts::expire_since`]), and drops the owned
/// list read with it.
pub(crate) fn refused(core: &Aperto, store: StoreSite, generation: u64) {
    core.accounts.expire_since(store, generation);
    core.stores.forget_owned(store);
}

/// Startup: imports Electron secrets once (see [`import_electron_secrets`]), then verifies every
/// store. Runs in the background. STARTUP PATH: never panics.
pub fn verify_all(core: &Aperto) -> Result<()> {
    core.accounts.move_from_keychain();
    if let Err(error) = import_electron_secrets(core) {
        log::warn!("Could not import the Electron app's sign-ins: {error:#}");
    }
    // Each store answers on its own time; one slow store does not hold up the others.
    std::thread::scope(|scope| {
        let checks: Vec<_> =
            StoreSite::ACCOUNTS.into_iter().map(|store| (store, scope.spawn(move || verify(core, store)))).collect();
        for (store, check) in checks {
            match check.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::warn!("Could not check the {} account: {error:#}", store.as_str()),
                Err(_) => log::warn!("Checking the {} account failed", store.as_str()),
            }
        }
    });
    Ok(())
}

/// Finishes a web sign-in: proves the account with the store, stores the credential, sets the
/// state, and drops the store's cached owned list. Owner: stores-a (dispatch), per-store logic in
/// each store module.
pub fn finish_sign_in(core: &Aperto, store: StoreSite, result: SignInResult) -> Result<()> {
    // Nothing read with a previous account may serve the new one.
    core.stores.forget_owned(store);
    let finished = match store {
        StoreSite::Steam => stores::steam::finish_sign_in(core, result),
        StoreSite::Epic => stores::epic::finish_sign_in(core, &result.url),
        StoreSite::Gog => {
            *core.stores.gog.access.lock().unwrap() = None;
            stores::gog::finish_sign_in(core, &result.url)
        }
        StoreSite::Dlsite => stores::dlsite::finish_sign_in(core, result),
        StoreSite::Itch => bail!("itch.io signs in with an API key."),
        StoreSite::F95 => bail!("F95zone signs in in the browser."),
    };
    core.stores.forget_owned(store);
    finished
}

/// DLsite's poll: whether these cookies are signed in.
pub fn poll_signed_in(store: StoreSite, cookies: &CookieJar) -> bool {
    store == StoreSite::Dlsite && stores::dlsite::signed_in(cookies)
}

/// Signs out: stops the store's downloads, deletes the credential (Epic: Legendary's sign-in),
/// forgets GOG's access token, revokes F95zone's tokens, sets `SignedOut`, and drops the cached
/// owned list. The sign-in window keeps no web data, so nothing of the session is left. Owner:
/// stores-a.
pub fn sign_out(core: &Aperto, store: StoreSite) -> Result<()> {
    // A download keeps going with the credential it read; signing out stops it.
    for download in core.downloads.list().iter().filter(|download| download.site == store) {
        core.downloads.stop(store, &download.game_id);
    }
    match store {
        StoreSite::Epic => stores::epic::sign_out(core)?,
        StoreSite::Gog => {
            // A refresh in flight would write a new token back after the sign-out.
            let _refresh = core.stores.gog.refresh.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            core.accounts.set_credential(store, None)?;
            *core.stores.gog.access.lock().unwrap() = None;
        }
        StoreSite::F95 => stores::f95::sign_out(core)?,
        _ => core.accounts.set_credential(store, None)?,
    }
    core.accounts.set(store, AccountState::SignedOut);
    core.stores.forget_owned(store);
    Ok(())
}

/// One-time import of Electron's `secrets/itch.bin` and `secrets/gog.bin` (Chromium safeStorage:
/// "v10" prefix, AES-128-CBC, key = PBKDF2-SHA1(Keychain "Aperto Safe Storage", "saltysalt",
/// 1003, 16), IV = 16 spaces) into the credential store. Undecryptable: skipped (signed out).
/// Never deletes the Electron files. Owner: stores-a.
pub fn import_electron_secrets(core: &Aperto) -> Result<()> {
    let secrets = core.data_dir.join("secrets");
    if !secrets.is_dir() || secrets.join(IMPORTED).exists() {
        return Ok(());
    }
    // Development and tests never read the user's Keychain (see `Accounts::new`).
    let real = crate::store::home().join("Library/Application Support/Aperto");
    let password = (!cfg!(test) && core.data_dir == real)
        .then(|| security_framework::passwords::get_generic_password("Aperto Safe Storage", "Aperto Key"))
        .and_then(|password| password.inspect_err(|error| log::warn!("No Electron Keychain key: {error}")).ok());
    import_secrets(core, password.as_deref())
}

/// Marks the import done, so a later sign-out is never undone by importing the old file again.
const IMPORTED: &str = ".imported-by-native-app";

fn import_secrets(core: &Aperto, password: Option<&[u8]>) -> Result<()> {
    let secrets = core.data_dir.join("secrets");
    for (store, file) in [(StoreSite::Itch, "itch.bin"), (StoreSite::Gog, "gog.bin")] {
        let Ok(blob) = std::fs::read(secrets.join(file)) else { continue };
        if core.accounts.credential(store)?.is_some() {
            continue;
        }
        match password.and_then(|password| decrypt_safe_storage(&blob, password)) {
            Some(secret) => core.accounts.set_credential(store, Some(&secret))?,
            None => log::warn!("The Electron app's {file} could not be decrypted; sign in again."),
        }
    }
    // Without the Keychain key nothing could be decrypted, so the next start tries again.
    if password.is_some() {
        std::fs::write(secrets.join(IMPORTED), "")?;
    }
    Ok(())
}

/// Chromium's macOS safeStorage format.
fn decrypt_safe_storage(blob: &[u8], password: &[u8]) -> Option<String> {
    use aes::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
    let data = blob.strip_prefix(b"v10")?;
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", 1003, &mut key);
    let mut buffer = data.to_vec();
    let plain = cbc::Decryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into())
        .decrypt_padded::<Pkcs7>(&mut buffer)
        .ok()?;
    String::from_utf8(plain.to_vec()).ok()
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
    fn credentials_are_private_files_in_the_data_folder() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let accounts = Accounts::new(dir.path(), Notifier::default());
        assert_eq!(accounts.credential(StoreSite::Itch).unwrap(), None);
        accounts.set_credential(StoreSite::Itch, Some("key")).unwrap();
        assert_eq!(accounts.credential(StoreSite::Itch).unwrap().as_deref(), Some("key"));
        let mode = |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(dir.path().join("credentials/itch")), 0o600);
        assert_eq!(mode(dir.path().join("credentials")), 0o700);
        accounts.set_credential(StoreSite::Itch, None).unwrap();
        accounts.set_credential(StoreSite::Itch, None).unwrap();
        assert_eq!(accounts.credential(StoreSite::Itch).unwrap(), None);
    }

    // Account state divergences (stores.md §1.3): each test names the ones it rules out.

    use crate::stores::downloads::StoreDownload;
    use crate::stores::epic;
    use crate::task::Cancel;
    use std::sync::Arc;

    fn open() -> (tempfile::TempDir, Arc<Aperto>) {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        (dir, core)
    }

    fn signed_in(name: &str) -> AccountState {
        AccountState::SignedIn { name: name.into() }
    }

    /// #2, #5, #17: an outage or a store's server error never signs an account out.
    #[test]
    fn an_outage_keeps_the_last_known_state() {
        let outage = || Err(crate::error::anyhow!("Steam could not be reached. Try again."));
        let expired = AccountState::Expired { name: "Ada".into() };
        assert_eq!(settled(StoreSite::Steam, &signed_in("Ada"), outage()), signed_in("Ada"));
        assert_eq!(settled(StoreSite::Steam, &expired, outage()), expired);
        assert_eq!(settled(StoreSite::Steam, &AccountState::Checking, outage()), signed_in("your Steam account"));
        assert_eq!(settled(StoreSite::Steam, &signed_in("Ada"), Ok(expired.clone())), expired);
    }

    /// #9, #11, #14: no credential means signed out, whatever library.json's old names say.
    #[test]
    fn a_store_without_a_credential_is_signed_out() {
        let (_dir, core) = open();
        core.store
            .update(|library| {
                library.itch_user = Some(crate::model::LegacyUser { id: "1".into(), name: "Ada".into() });
                Ok(())
            })
            .unwrap();
        verify_all(&core).unwrap();
        assert!(core.accounts.all().iter().all(|(_, state)| *state == AccountState::SignedOut));
    }

    /// #18 and startup races: a check of the old credential never overrides a sign-in or
    /// sign-out that finished while it ran, even one that looks the same as before.
    #[test]
    fn a_late_check_never_overrides_a_newer_sign_in_or_out() {
        let (_dir, core) = open();
        let dlsite = signed_in("your DLsite account");
        core.accounts.set(StoreSite::Dlsite, dlsite.clone());
        let checking = core.accounts.generation(StoreSite::Dlsite);
        // Signed out and in again as another DLsite account, which shows the same.
        core.accounts.set(StoreSite::Dlsite, AccountState::SignedOut);
        core.accounts.set(StoreSite::Dlsite, dlsite.clone());
        apply(&core, StoreSite::Dlsite, checking, AccountState::Expired { name: "your DLsite account".into() });
        assert_eq!(core.accounts.state(StoreSite::Dlsite), dlsite);

        core.stores.owned.lock().unwrap().insert(StoreSite::Gog, Vec::new());
        let current = core.accounts.generation(StoreSite::Gog);
        apply(&core, StoreSite::Gog, current, AccountState::Expired { name: "Ada".into() });
        assert_eq!(core.accounts.state(StoreSite::Gog), AccountState::Expired { name: "Ada".into() });
        assert!(core.stores.owned.lock().unwrap().is_empty());
    }

    /// #6, #7, #15, #16: signing out leaves nothing of the account: no credential, no access
    /// token, no owned list, no download still using it.
    #[test]
    fn signing_out_leaves_nothing_of_the_account() {
        let (_dir, core) = open();
        core.accounts.set_credential(StoreSite::Gog, Some("refresh")).unwrap();
        core.accounts.set(StoreSite::Gog, signed_in("Ada"));
        *core.stores.gog.access.lock().unwrap() = Some(("access".into(), i64::MAX));
        core.stores.owned.lock().unwrap().insert(StoreSite::Gog, Vec::new());
        let cancel = Cancel::new();
        let download = StoreDownload {
            site: StoreSite::Gog,
            game_id: "1".into(),
            title: "Game".into(),
            detail: String::new(),
            progress: None,
        };
        core.downloads.list.lock().unwrap().push((download, cancel.clone()));

        sign_out(&core, StoreSite::Gog).unwrap();
        assert_eq!(core.accounts.credential(StoreSite::Gog).unwrap(), None);
        assert_eq!(core.accounts.state(StoreSite::Gog), AccountState::SignedOut);
        assert_eq!(*core.stores.gog.access.lock().unwrap(), None);
        assert!(core.stores.owned.lock().unwrap().is_empty());
        assert!(cancel.is_cancelled());
    }

    /// #11: Epic signs out even when Legendary is not installed.
    #[test]
    fn epic_signs_out_without_legendary() {
        let (_dir, core) = open();
        epic::tests::signed_in_user(&core);
        verify(&core, StoreSite::Epic).unwrap();
        assert_eq!(core.accounts.state(StoreSite::Epic), signed_in("Ada"));
        sign_out(&core, StoreSite::Epic).unwrap();
        assert!(!epic::user_file(&core).exists());
        assert_eq!(core.accounts.state(StoreSite::Epic), AccountState::SignedOut);
    }

    /// #10: Epic is asked online; a refused sign-in shows Expired, an outage keeps it signed in.
    #[test]
    fn epic_state_comes_from_epic_not_from_the_offline_name() {
        let (_dir, core) = open();
        epic::tests::signed_in_user(&core);
        epic::tests::fake_legendary(&core, r#"echo '{"account":"Ada Online"}'"#);
        verify(&core, StoreSite::Epic).unwrap();
        assert_eq!(core.accounts.state(StoreSite::Epic), signed_in("Ada Online"));

        // Legendary deletes its user file when Epic refuses the refresh token.
        epic::tests::fake_legendary(&core, r#"rm "$LEGENDARY_CONFIG_PATH/user.json"; exit 1"#);
        core.accounts.set(StoreSite::Epic, AccountState::Checking);
        verify(&core, StoreSite::Epic).unwrap();
        assert_eq!(core.accounts.state(StoreSite::Epic), AccountState::Expired { name: "Ada".into() });

        epic::tests::signed_in_user(&core);
        epic::tests::fake_legendary(&core, "echo 'HTTP request for login failed' >&2; exit 1");
        core.accounts.set(StoreSite::Epic, AccountState::Checking);
        verify(&core, StoreSite::Epic).unwrap();
        assert_eq!(core.accounts.state(StoreSite::Epic), signed_in("Ada"));
    }

    /// Switching accounts: Legendary keeps a stored sign-in that still works rather than trade
    /// the new code, so the old one must go first. A code Legendary refuses signs nobody in.
    #[test]
    fn signing_in_to_epic_as_someone_else_never_keeps_the_old_session() {
        let (_dir, core) = open();
        epic::tests::signed_in_user(&core);
        epic::tests::fake_legendary(
            &core,
            r#"user="$LEGENDARY_CONFIG_PATH/user.json"
case "$1" in
  auth) [ -f "$user" ] && exit 0
        [ "$3" = "good" ] && echo '{"displayName":"Bea"}' > "$user"; exit 0 ;;
  status) grep -q Bea "$user" && echo '{"account":"Bea"}' || echo '{"account":"Ada"}' ;;
esac"#,
        );
        let result = |code: &str| SignInResult {
            url: format!("https://localhost/launcher/authorized?code={code}"),
            cookies: CookieJar::default(),
        };
        finish_sign_in(&core, StoreSite::Epic, result("good")).unwrap();
        assert_eq!(core.accounts.state(StoreSite::Epic), signed_in("Bea"));

        let error = finish_sign_in(&core, StoreSite::Epic, result("refused")).unwrap_err();
        assert_eq!(error.to_string(), "Legendary could not sign in to Epic with that code. Try again.");
        assert_eq!(core.accounts.state(StoreSite::Epic), AccountState::SignedOut);
    }

    /// #1, #8, #12: an expired or signed-out account lists nothing, with the copy that says why.
    #[test]
    fn owned_games_follow_the_account_state() {
        let (_dir, core) = open();
        core.accounts.set(StoreSite::Steam, AccountState::SignedOut);
        let error = crate::stores::owned_games(&core, StoreSite::Steam).unwrap_err();
        assert_eq!(error.to_string(), "Sign in to Steam in Settings first.");
        core.accounts.set(StoreSite::Itch, AccountState::Expired { name: "Ada".into() });
        let error = crate::stores::owned_games(&core, StoreSite::Itch).unwrap_err();
        assert_eq!(error.to_string(), "itch.io signed Aperto out. Sign in again in Settings.");
    }

    /// #9: Electron's secrets come over once; a later sign-out is never undone by importing again.
    #[test]
    fn electron_secrets_are_imported_once() {
        use aes::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
        let (dir, core) = open();
        let mut key = [0u8; 16];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(b"password", b"saltysalt", 1003, &mut key);
        let mut buffer = [0u8; 16];
        buffer[..12].copy_from_slice(b"itch-api-key");
        let sealed = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into())
            .encrypt_padded::<Pkcs7>(&mut buffer, 12)
            .unwrap()
            .to_vec();
        std::fs::create_dir_all(dir.path().join("secrets")).unwrap();
        std::fs::write(dir.path().join("secrets/itch.bin"), [b"v10".as_slice(), &sealed].concat()).unwrap();
        std::fs::write(dir.path().join("secrets/gog.bin"), b"v10 not a sealed token").unwrap();

        import_secrets(&core, Some(b"password")).unwrap();
        assert_eq!(core.accounts.credential(StoreSite::Itch).unwrap().as_deref(), Some("itch-api-key"));
        assert_eq!(core.accounts.credential(StoreSite::Gog).unwrap(), None);

        sign_out(&core, StoreSite::Itch).unwrap();
        import_electron_secrets(&core).unwrap();
        assert_eq!(core.accounts.credential(StoreSite::Itch).unwrap(), None);
        assert!(dir.path().join("secrets/itch.bin").exists());
    }
}
