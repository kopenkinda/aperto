//! The store sign-in window: a WKWebView in its own 480x720 window titled "Sign in", child of
//! the main window, Escape closes it, `target=_blank` https links open in the browser
//! (spec: stores.md §2). Owner: stores-a.
//!
//! Every window gets a fresh, non-persistent website data store: nothing of a previous sign-in
//! (another account, a signed-out session) can complete the next one, and nothing outlives the
//! window. The cookies a sign-in proves are handed to core, which keeps them as the credential.
//! One sign-in window is open at a time; asking for another brings the open one to the front.

use aperto_core::accounts::{self, Cookie, CookieJar, SignInDone, SignInPage, SignInResult};
use aperto_core::model::StoreSite;
use block2::{DynBlock, RcBlock};
use futures::channel::{mpsc, oneshot};
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::*;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSEvent, NSEventType, NSResponder, NSWindow, NSWindowDelegate,
    NSWindowOrderingMode, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSHTTPCookie, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
    NSURLRequest,
};
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKUIDelegate, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::time::Duration;

/// Opens the sign-in window for `page`. Resolves with the redirect (or poll) result and the
/// cookies of its data store; `None` when the user closed the window.
pub fn sign_in(page: SignInPage, cx: &mut App) -> Task<Option<SignInResult>> {
    let Some(mtm) = MainThreadMarker::new() else { return Task::ready(None) };
    if let Some(open) = OPEN.with_borrow(Clone::clone) {
        open.makeKeyAndOrderFront(None);
        return Task::ready(None);
    }
    let (send, mut signals) = mpsc::unbounded();
    let window = SignInWindow::open(mtm, &page, send);
    OPEN.set(Some(window.window.clone()));
    // Only DLsite's sign-in is polled.
    let poll = (page.done == SignInDone::Poll).then_some(StoreSite::Dlsite);
    cx.spawn(async move |cx| {
        let signed_in = async |cx: &mut AsyncApp, store: StoreSite| {
            let cookies = window.cookies().await;
            let check = cookies.clone();
            let yes = cx.background_spawn(async move { accounts::poll_signed_in(store, &check) }).await;
            yes.then(|| SignInResult { url: window.url(), cookies })
        };
        let result = loop {
            let tick = cx.background_executor().timer(Duration::from_millis(1500)).fuse();
            let mut tick = std::pin::pin!(tick);
            futures::select! {
                signal = signals.next() => match signal {
                    Some(Signal::Redirect(url)) => break Some(SignInResult { url, cookies: window.cookies().await }),
                    // Closing still counts when the session signed in meanwhile.
                    _ => break match poll {
                        Some(store) => signed_in(cx, store).await,
                        None => None,
                    },
                },
                // One check at a time: the next waits for this one to answer.
                _ = tick => if let Some(store) = poll
                    && let Some(result) = signed_in(cx, store).await
                {
                    break Some(result);
                },
            }
        };
        drop(window);
        result
    })
}

thread_local! {
    static OPEN: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

enum Signal {
    /// The page went to the store's done address (the navigation was cancelled).
    Redirect(String),
    Closed,
}

/// The window, its web view and the objects that must live as long as they do. Dropping it
/// (the sign-in ended, or its task was dropped) closes the window and frees the one slot.
struct SignInWindow {
    window: Retained<NSWindow>,
    web_view: Retained<WKWebView>,
    _delegate: Retained<SignInDelegate>,
}

impl Drop for SignInWindow {
    fn drop(&mut self) {
        OPEN.set(None);
        self.window.close();
    }
}

impl SignInWindow {
    fn open(mtm: MainThreadMarker, page: &SignInPage, signals: mpsc::UnboundedSender<Signal>) -> SignInWindow {
        let size = NSSize::new(480.0, 720.0);
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        // SAFETY: standard AppKit and WebKit setup on the main thread; the window is not released
        // on close because this struct owns it.
        unsafe {
            let window: Retained<EscapeWindow> = msg_send![
                super(EscapeWindow::alloc(mtm).set_ivars(())),
                initWithContentRect: NSRect::new(NSPoint::new(0.0, 0.0), size),
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ];
            let window = Retained::into_super(window);
            window.setReleasedWhenClosed(false);
            window.setTitle(&NSString::from_str("Sign in"));

            let configuration = WKWebViewConfiguration::new(mtm);
            configuration.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            let web_view = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), size),
                &configuration,
            );
            if let Some(agent) = page.user_agent {
                web_view.setCustomUserAgent(Some(&NSString::from_str(agent)));
            }
            let redirect = match page.done {
                SignInDone::Redirect(prefix) => Some(prefix),
                SignInDone::Poll => None,
            };
            let delegate = SignInDelegate::new(mtm, redirect, signals);
            web_view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            web_view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            window.setContentView(Some(&web_view));

            // A child window rather than a sheet, which on macOS has no close button: the store's
            // page can then always be left with the close button or Escape.
            let app = NSApplication::sharedApplication(mtm);
            match app.mainWindow().or_else(|| app.keyWindow()) {
                Some(parent) => {
                    let frame = parent.frame();
                    let x = frame.origin.x + (frame.size.width - size.width) / 2.0;
                    let y = frame.origin.y + (frame.size.height - size.height) / 2.0;
                    window.setFrameOrigin(NSPoint::new(x, y.max(0.0)));
                    parent.addChildWindow_ordered(&window, NSWindowOrderingMode::Above);
                }
                None => window.center(),
            }
            window.makeKeyAndOrderFront(None);

            if let Some(url) = NSURL::URLWithString(&NSString::from_str(&page.url)) {
                web_view.loadRequest(&NSURLRequest::requestWithURL(&url));
            }
            SignInWindow { window, web_view, _delegate: delegate }
        }
    }

    /// The address the page shows now.
    fn url(&self) -> String {
        // SAFETY: read on the main thread.
        unsafe { self.web_view.URL() }
            .and_then(|url| url.absoluteString())
            .map(|url| url.to_string())
            .unwrap_or_default()
    }

    /// Every cookie the window's data store holds, for every site the sign-in went through.
    async fn cookies(&self) -> CookieJar {
        let (send, receive) = oneshot::channel();
        let send = Cell::new(Some(send));
        let block = RcBlock::new(move |cookies: NonNull<NSArray<NSHTTPCookie>>| {
            // SAFETY: WebKit passes a valid array for the duration of the call.
            let cookies = unsafe { cookies.as_ref() };
            if let Some(send) = send.take() {
                let _ = send.send(CookieJar(cookies.iter().map(|cookie| cookie_of(&cookie)).collect()));
            }
        });
        // SAFETY: WebKit keeps (copies) the block until it has called it, on the main thread.
        unsafe { self.web_view.configuration().websiteDataStore().httpCookieStore().getAllCookies(&block) };
        receive.await.unwrap_or_default()
    }
}

define_class!(
    /// A window that closes on Escape before the page sees the key, like Electron's
    /// `before-input-event`.
    // SAFETY: NSWindow may be subclassed; this adds no ivars and no Drop.
    #[unsafe(super(NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ApertoSignInWindow"]
    struct EscapeWindow;

    impl EscapeWindow {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            const ESCAPE: u16 = 53;
            if event.r#type() == NSEventType::KeyDown && event.keyCode() == ESCAPE {
                self.close();
                return;
            }
            // SAFETY: forwards to NSWindow's own handling.
            unsafe { msg_send![super(self), sendEvent: event] }
        }
    }
);

struct DelegateState {
    redirect: Option<&'static str>,
    signals: mpsc::UnboundedSender<Signal>,
    done: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ApertoSignInDelegate"]
    #[ivars = DelegateState]
    struct SignInDelegate;

    unsafe impl NSObjectProtocol for SignInDelegate {}

    unsafe impl NSWindowDelegate for SignInDelegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            let _ = self.ivars().signals.unbounded_send(Signal::Closed);
        }
    }

    unsafe impl WKNavigationDelegate for SignInDelegate {
        /// Asked before every navigation and server redirect is requested.
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_policy(
            &self,
            _web_view: &WKWebView,
            action: &WKNavigationAction,
            decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let policy =
                if self.finishes(action) { WKNavigationActionPolicy::Cancel } else { WKNavigationActionPolicy::Allow };
            decide.call((policy,));
        }
    }

    unsafe impl WKUIDelegate for SignInDelegate {
        /// Links that open new windows, such as help pages, go to the browser; never in-app.
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            _web_view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            // SAFETY: reading the request WebKit passed, on the main thread.
            let url = unsafe { action.request().URL() };
            if let Some(url) = url.filter(|url| url.scheme().is_some_and(|scheme| scheme.to_string() == "https")) {
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
            None
        }
    }
);

impl SignInDelegate {
    fn new(
        mtm: MainThreadMarker,
        redirect: Option<&'static str>,
        signals: mpsc::UnboundedSender<Signal>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateState { redirect, signals, done: Cell::new(false) });
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }

    /// Whether a main-frame navigation goes to the store's done address: then it is cancelled
    /// before it is requested (Epic's address carries the code to `localhost`), and the sign-in
    /// ends with that address.
    fn finishes(&self, action: &WKNavigationAction) -> bool {
        let state = self.ivars();
        let Some(prefix) = state.redirect else { return false };
        // SAFETY: reading the action WebKit passed, on the main thread.
        let (main_frame, url) = unsafe {
            (
                action.targetFrame().is_none_or(|frame| frame.isMainFrame()),
                action.request().URL().and_then(|url| url.absoluteString()).map(|url| url.to_string()),
            )
        };
        let Some(url) = url.filter(|url| main_frame && url.starts_with(prefix)) else { return false };
        if !state.done.replace(true) {
            let _ = state.signals.unbounded_send(Signal::Redirect(url));
        }
        true
    }
}

fn cookie_of(cookie: &NSHTTPCookie) -> Cookie {
    Cookie {
        name: cookie.name().to_string(),
        value: cookie.value().to_string(),
        // NSHTTPCookie, like the jar, starts a domain cookie's domain with a dot.
        domain: cookie.domain().to_string(),
        path: cookie.path().to_string(),
        expires: cookie.expiresDate().map(|date| date.timeIntervalSince1970() as i64),
        secure: cookie.isSecure(),
        http_only: cookie.isHTTPOnly(),
    }
}
